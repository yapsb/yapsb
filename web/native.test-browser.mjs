// ENGINE=chromium|webkit YAPSB_BIN=... node web/native.test-browser.mjs
// Optional executable overrides: BROWSER_EXE (Chromium), WEBKIT_EXE (WebKit).
// Only the read API listens (on loopback). Playwright acts as the static host
// and sends each resource request to a fresh, private preview-scgi process.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { assemble } from './assemble.mjs';

const engine = process.env.ENGINE || 'chromium';
assert.ok(['chromium','webkit'].includes(engine));
const playwright = createRequire(import.meta.url)('playwright-core');
const bin = process.env.YAPSB_BIN || fileURLToPath(new URL('../target/release/yapsb',import.meta.url));
const parent = realpathSync(tmpdir());
const tmp = mkdtempSync(join(parent,'native-media-'));
const site = join(tmp,'site'), work = join(tmp,'library'), cache = join(tmp,'thumbs');
const env = { PATH:process.env.PATH, HOME:tmp, TMPDIR:tmp };
const run = (args,input,extra) => execFileSync(bin,['-C',work,...args],{
  env:{...env,...extra}, input, timeout:15000,
});
const cli = (args,input) => JSON.parse(run(args,input));
const local = (type,title,data) => String(cli(['local','-'],JSON.stringify({type,data:{content:{title},...data}})));

function scgi(method,fields,body='') {
  const head = ['CONTENT_LENGTH',String(Buffer.byteLength(body)),'SCGI','1','REQUEST_METHOD',method,...fields,''].join('\0');
  const out = run(['preview-scgi'],`${Buffer.byteLength(head)}:${head},${body}`,{YAPSB_THUMBNAIL_CACHE:cache});
  const end = out.indexOf('\r\n\r\n');
  assert.ok(end > 0,'missing SCGI response headers');
  const headers = {};
  for (const line of out.toString('ascii',0,end).split('\r\n')) {
    const colon = line.indexOf(':');
    assert.ok(colon > 0);
    headers[line.slice(0,colon).toLowerCase()] = line.slice(colon+1).trim();
  }
  const status = parseInt(headers.status,10);
  delete headers.status;
  const bytes = out.subarray(end+4);
  assert.match(headers['cache-control'],/\bno-store\b/);
  assert.equal(headers['x-content-type-options'],'nosniff');
  if (method === 'HEAD') assert.equal(bytes.length,0);
  else assert.equal(headers['content-length'],String(bytes.length));
  return {status,headers,body:bytes};
}

let browser,server;
try {
  assemble(site,{gateway:true,thumbnails:true,nativeMedia:true});
  mkdirSync(cache,{mode:0o700});
  cli(['init']);
  const executablePath = engine === 'webkit' ? process.env.WEBKIT_EXE : process.env.BROWSER_EXE;
  browser = await playwright[engine].launch({env,executablePath});
  const page = await browser.newPage({viewport:{width:640,height:320},serviceWorkers:'block'});
  await page.setContent('<style>body{background:linear-gradient(120deg,#124,#fde)}</style>');
  const png = await page.screenshot();
  const text = '合成舞台说明';
  const image = {title:'布景.png',blob:cli(['put','-','--ext','png'],png)};
  const note = {title:'说明.txt',blob:cli(['put','-','--ext','txt'],text)};
  const file = local('File',image.title,{blob:image.blob});
  const txt = local('File',note.title,{blob:note.blob});
  const sparse = local('FileCollection','稀疏分镜',{entries:{positioned:[
    {position:'-5',value:image},{position:'33',value:note},
  ]}});
  // Same bytes, distinct slots: the renderer must not reuse a URL by digest.
  const plain = local('FileCollection','连续分镜',{entries:[image,image,image]});
  server = spawn(bin,['-C',work,'serve','--port','0'],{env,stdio:['ignore','pipe','inherit']});
  const [line] = await Promise.race([
    once(server.stdout,'data',{signal:AbortSignal.timeout(10000)}),
    once(server,'exit').then(()=>{throw Error('serve exited before startup');}),
  ]);
  const {origin,hostname} = new URL(line.toString().trim());
  assert.equal(hostname,'127.0.0.1');
  await page.setViewportSize({width:1240,height:820});
  page.setDefaultTimeout(10000);
  const failure = Promise.withResolvers();
  page.on('pageerror',failure.reject);
  let allowedView,allowedPost,denial;
  const gets = new Set();
  async function handle(route) {
    const req = route.request(), method = req.method(), path = new URL(req.url()).pathname;
    assert.equal(req.url(),origin+path);
    if (denial?.hit) assert.ok(!req.isNavigationRequest(),'access loss must not reload the page');
    if (path === '/api/model' && denial?.hit) {
      assert.equal(method,'GET');
      denial.checked = true;
      return route.fulfill({status:403,body:''});
    }
    if (path.startsWith('/api/')) return route.continue();
    if (path === '/preview') {
      assert.equal(method,'POST');
      assert.ok(allowedPost,'unsolicited preview POST');
      assert.deepEqual(req.postDataJSON(),{id:allowedPost,key:note.blob,maxBytes:1048576});
      allowedPost = undefined;
      const headers = await req.allHeaders();
      const result = scgi(method,['CONTENT_TYPE',headers['content-type'],'PREVIEW_ACTION',headers['x-stuffbase-action']],req.postData());
      assert.equal(result.status,200);
      assert.equal(result.headers['content-type'],'application/octet-stream');
      assert.deepEqual(result.body,Buffer.from(text));
      return route.fulfill(result);
    }
    if (path.startsWith('/media/')) {
      assert.ok(method === 'GET' || method === 'HEAD');
      assert.equal(req.postData(),null);
      if (path === denial?.path) {
        denial.hit = true;
        return route.fulfill({status:denial.status,body:''});
      }
      const thumbnail = path.endsWith('/thumbnail');
      if (!thumbnail) assert.equal(path,allowedView,'unexpected original request');
      const fields = ['REQUEST_URI',path,'MEDIA_ACTION','native'];
      const range = req.headers().range;
      if (range) fields.push('HTTP_RANGE',range);
      const result = scgi(method,fields);
      const {status,headers,body} = result;
      assert.equal(status,range ? 206 : 200,`${method} ${path}: ${status}`);
      assert.equal(headers['content-type'],thumbnail ? 'image/jpeg' : 'image/png');
      assert.equal(headers['content-disposition'],'inline');
      assert.equal(headers['cross-origin-resource-policy'],'same-origin');
      if (method === 'GET' && !range) {
        assert.equal(req.resourceType(),'image');
        gets.add(path);
      }
      if (thumbnail) {
        assert.ok(body.length <= 262144 && body[0] === 255 && body[1] === 216 && body.at(-2) === 255 && body.at(-1) === 217);
      } else if (range) {
        assert.equal(range,'bytes=0-7');
        assert.equal(headers['content-range'],`bytes 0-7/${png.length}`);
        assert.deepEqual(body,png.subarray(0,8));
      } else {
        assert.equal(headers['content-length'],String(png.length));
        if (method === 'GET') assert.deepEqual(body,png);
      }
      return route.fulfill(result);
    }
    assert.match(path,/^\/(?:index\.html|(?:yapsb\/)?[a-z-]+\.(?:js|css))?$/);
    return route.fulfill({path:join(site,path === '/' ? 'index.html' : path)});
  }
  await page.context().route('**/*',route=>handle(route).catch(failure.reject));
  await Promise.race([failure.promise,exercise()]);

  async function exercise() {
    const dialog = page.locator('.sb-preview');
    const openRecord = id=>page.locator(`#result .record-open[data-id="${id}"]`).click();
    const close = async()=>{
      await dialog.locator('.preview-close').click();
      await dialog.waitFor({state:'detached'});
      allowedView = undefined;
    };
    async function loaded(selector,path) {
      await page.waitForFunction(([selector,url])=>{
        const img = document.querySelector(selector);
        return img?.src === url && img.complete && img.naturalWidth > 0;
      },[selector,origin+path]);
      assert.ok(gets.has(path),`missing GET ${path}`);
      return page.locator(selector);
    }
    async function thumbnail(base) {
      const img = await loaded('.sb-thumbnail img[loading=lazy]',base+'/thumbnail');
      assert.ok(await img.evaluate(img=>Math.max(img.naturalWidth,img.naturalHeight)<=480));
    }
    async function view(base,open) {
      allowedView = base+'/view';
      await open();
      const img = await loaded('.sb-preview .preview-image',allowedView);
      assert.equal(await img.evaluate(img=>img.naturalWidth),640);
      assert.equal(await dialog.locator('a.preview-download:not([download])').evaluate(a=>a.href),origin+base+'/download');
    }
    async function readText(id,open) {
      allowedView = undefined;
      allowedPost = id;
      await open();
      assert.equal(await dialog.locator('.preview-text').textContent(),text);
      assert.equal(allowedPost,undefined,'missing text POST');
    }
    const filePath = `/media/${file}/file`;
    await page.goto(origin+'/#?type=File');
    await page.locator('.record.schema-row').first().waitFor();
    await page.click('#select');
    await page.selectOption('[aria-label="记录展示"]','yapsb.media');
    await page.click('.select-apply');
    await thumbnail(filePath);
    assert.deepEqual([...gets],[filePath+'/thumbnail']);
    await view(filePath,()=>page.click('.yapsb-media .sb-thumbnail'));
    await page.evaluate(async path=>{
      const head = await fetch(path,{method:'HEAD'});
      const part = await fetch(path,{headers:{Range:'bytes=0-7'}});
      if (head.status !== 200 || part.status !== 206 || (await part.arrayBuffer()).byteLength !== 8) throw Error('HEAD/Range');
    },allowedView);
    await close();
    await readText(txt,()=>page.click('.yapsb-media .yapsb-preview'));
    await close();
    await openRecord(file);
    await view(filePath,()=>page.click('#detail .yapsb-file-action .yapsb-preview'));
    await close();

    await page.goto(origin+'/#?type=FileCollection');
    await openRecord(sparse);
    const toggle = page.getByText('显示缩略图',{exact:true});
    await toggle.click();
    const entry = `/media/${sparse}/entry/-5`;
    await thumbnail(entry);
    await view(entry,()=>page.click('.yapsb-entries .sb-thumbnail'));
    assert.match(await dialog.locator('.preview-info').textContent(),/位置 -5/);
    const next = ()=>page.keyboard.press('ArrowRight');
    await readText(sparse,next);
    assert.match(await dialog.locator('.preview-info').textContent(),/位置 33/);
    await close();
    await page.goBack();
    await openRecord(plain);
    const base = `/media/${plain}/entry/`;
    await view(base+'0',()=>page.locator('.yapsb-entries .yapsb-preview').first().click());
    await view(base+'1',next);

    // An image error alone cannot identify an expired session. Confirm that
    // the host rechecks access before clearing the reader and its modal.
    async function denied(path,status,open) {
      const before = page.url();
      allowedView = undefined;
      denial = {path,status};
      await open();
      await page.locator('#connect').waitFor();
      assert.ok(denial.hit && denial.checked);
      assert.equal(await page.locator('.sb-preview, #detail > *, #result > *').count(),0);
      assert.equal(page.url(),before);
      denial = undefined;
    }
    await denied(base+'2/view',401,next);
    await page.reload();
    await denied(base+'0/thumbnail',403,()=>toggle.click());
    console.log(`PASS (${engine}): native thumbnails, image previews, HEAD/Range, text POST, sparse and ordinary slots, access loss`);
  }
} finally {
  if (server?.pid && server.exitCode === null && server.signalCode === null) {
    const stop = once(server,'exit');
    server.kill();
    await stop;
  }
  await browser?.close();
  assert.equal(dirname(tmp),parent);
  assert.equal(realpathSync(tmp),tmp);
  rmSync(tmp,{recursive:true});
}
