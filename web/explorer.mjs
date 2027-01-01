// Real read API, temporary synthetic library. Playwright supplies the demo host;
// it never exposes a local directory, credentials or a persistent listener.
import assert from 'node:assert/strict';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { assemble } from './assemble.mjs';
import { fixtures, gatewayFixtures, checkPreviews } from './preview-tests.mjs';
import { thumbnailGateway, checkGallery } from './thumbnail-tests.mjs';
import { checkGroupView, groupFixtures } from './group-tests.mjs';
import { createSavedViews, savedLink, saveView } from './saved-tests.mjs';

const { chromium } = createRequire(import.meta.url)('playwright-core');
const project = fileURLToPath(new URL('../',import.meta.url));
const bin = process.env.YAPSB_BIN || resolve(project,'target/release/yapsb');
const parent = realpathSync(tmpdir());
const tmp = mkdtempSync(join(parent,'smart-views-'));
const site = join(tmp,'site'), work = join(tmp,'library'), saved = join(tmp,'saved');
const env = { PATH:process.env.PATH, HOME:tmp, TMPDIR:tmp };
const cli = (args,input) => JSON.parse(execFileSync(bin,['-C',work,...args],{ env,input }));
const preview = process.env.PREVIEW === '1';
const localPicker = process.env.LOCAL_PICKER === '1';
const thumbnails = process.env.THUMBNAIL_TEST === '1';
const groups = process.env.GROUP_VIEW_TEST === '1';
const gateway = thumbnails || process.env.GATEWAY_TEST === '1';
const covers = [];
const demo = !localPicker && !gateway;
const allowed = new Map(), reads = [];
function put(ext,data) {
  const key = cli(['put','-','--ext',ext],data);
  allowed.set(key,Buffer.byteLength(data));
  return key;
}
// The simulated gateway is deliberately limited to the fields in the synthetic
// fixtures. Check ownership against the real temporary library on every read.
async function checkPreview(request,origin) {
  assert.equal(request.method(),'POST');
  const headers = await request.allHeaders();
  assert.equal(headers.origin,origin);
  // Chromium can add Sec-Fetch-Site only after the interception point.
  if ('sec-fetch-site' in headers) assert.equal(headers['sec-fetch-site'],'same-origin');
  assert.equal(headers['content-type'],'application/json');
  assert.equal(headers['x-stuffbase-action'],'preview');
  const body = request.postDataJSON();
  const { id, key, maxBytes } = body;
  if (thumbnails && body.variant === 'thumbnail') {
    assert.deepEqual(body,{id,key,maxBytes:262144,variant:'thumbnail'});
  } else assert.deepEqual(body,{id,key,maxBytes});
  assert.match(id,/^[1-9][0-9]{0,18}$/);
  assert.ok(allowed.has(key));
  const item = cli(['get',id]);
  assert.equal(String(item.id),id);
  const { type, data } = item;
  const source = data.content?.record.base.sources.some(s=>s.original === key);
  const entries = data.entries?.positioned?.map(e=>e.value) ?? data.entries;
  assert.ok(source || (type === 'File' && data.blob === key) ||
    (type === 'FileCollection' && entries.some(e=>e.blob === key)) ||
    (type === 'Writing' && data.body.includes(`](blob:${key})`)), '原件不属于此实体');
  return body;
}

let server,browser,owners,denyPreview = false;
try {
  assert.ok(!gateway || !localPicker,'GATEWAY_TEST and LOCAL_PICKER are mutually exclusive');
  assemble(site,{ demo, gateway, thumbnails });
  mkdirSync(saved,{ mode:0o700 });
  cli(['init']);
  const blob = put('txt','abc');
  const {bindings} = cli(['import',resolve(project,'examples/library.json')]);
  cli(['import',resolve(project,'examples/increment.yaml'),'--format','yaml']);
  const member = String(bindings.find(b=>b.key === 'crew').id);
  cli(['local','-'],JSON.stringify({type:'Identity',data:{members:[{identity:member}]}}));
  if (groups) groupFixtures(cli,bindings);
  browser = await chromium.launch({ headless:!preview, executablePath:process.env.BROWSER_EXE, args:['--disable-gpu'] });
  const collection = await fixtures({ browser, put, cli, blob });
  if (gateway) owners = gatewayFixtures({ cli, put, bindings, collection, blob });
  if (thumbnails) {
    mkdirSync(join(tmp,'thumbs'),{mode:0o700});
    for (let i=0; i<12; i++) cli(['local','-'],JSON.stringify({type:'File',data:{
      content:{title:`分镜 ${i+1}`},blob:collection.key,
    }}));
  }
  server = spawn(bin,['-C',work,'serve','--port','0','--saved-queries',saved],{ env,stdio:['ignore','pipe','inherit'] });
  const [line] = await Promise.race([once(server.stdout,'data'),once(server,'exit').then(()=>{throw Error('启动失败')})]);
  const url = new URL(line.toString().trim());
  assert.equal(url.hostname,'127.0.0.1');
  const page = await browser.newPage({ viewport:{width:1240,height:820} });
  page.setDefaultTimeout(5000);
  // Test-only capability: fixed binary, fixed temporary workspace, exact set of
  // synthetic objects. Never install this bridge on an ordinary browser page.
  async function cat(frame,{ id, key, maxBytes }) {
    if (frame !== page.mainFrame() || new URL(frame.url()).origin !== url.origin || !allowed.has(key) ||
        !Number.isSafeInteger(maxBytes) || allowed.get(key) > maxBytes || maxBytes > 32*1024*1024)
      throw Error('不可用');
    reads.push({id,key});
    const {stdout} = await promisify(execFile)(bin,['-C',work,'cat',key],{env,encoding:'buffer',maxBuffer:maxBytes,timeout:10000});
    return stdout;
  }
  if (demo) await page.exposeBinding('readSyntheticOriginal',async ({ frame },key,maxBytes)=>
    (await cat(frame,{key,maxBytes})).toString('base64'));
  const errors = [], queries = [], paths = new Set(), writes = [];
  page.on('pageerror',e=>errors.push(e.message));
  page.on('response',res=>{ if (!res.ok()) errors.push(`${res.status()} ${res.url()}`); });
  const failure = Promise.withResolvers();
  async function handle(route) {
    const request = route.request(), target = new URL(request.url());
    if (target.origin !== url.origin) {
      errors.push('unexpected external request');
      return route.abort();
    }
    const path = target.pathname;
    if (gateway && path === '/preview') {
      assert.equal(target.href,new URL('/preview',url).href);
      const params = await checkPreview(request,url.origin);
      if (denyPreview) return route.fulfill({status:403,body:'synthetic denial'});
      if (params.variant === 'thumbnail') {
        covers.push(params.id);
        const jpeg = await thumbnailGateway({bin,work,env,cache:join(tmp,'thumbs')},params);
        return route.fulfill({contentType:'image/jpeg',body:jpeg});
      }
      const body = await cat(request.frame(),params);
      return route.fulfill({contentType:'application/octet-stream',body});
    }
    if (path.startsWith('/api/')) {
      paths.add(path);
      if (path === '/api/query') queries.push(request.postDataJSON());
      if (path === '/api/saved' && request.method() !== 'GET') writes.push(request.postDataJSON().name);
      return route.continue();
    }
    assert.match(path,/^\/(?:index\.html|(?:yapsb\/)?[a-z-]+\.(?:js|css)|pdf(?:\.worker)?\.mjs)?$/);
    return route.fulfill({path:join(site,path === '/' ? 'index.html' : path)});
  }
  // Route assertions must still unwind through the synthetic workspace cleanup.
  await page.context().route('**/*',route=>handle(route).catch(failure.reject));
  const [savedResponse] = await Promise.race([failure.promise,Promise.all([
    page.waitForResponse(r=>r.url().endsWith('/api/saved')),
    page.goto(url.href),
  ])]);
  assert.equal(savedResponse.request().method(),'GET');
  assert.deepEqual((await savedResponse.json()).items,[]);
  await page.locator('.schema-row').first().waitFor();
  assert.deepEqual(queries[0].select,{});
  assert.deepEqual(writes,[]);
  assert.equal(await page.locator('#sidebar a').count(),0);
  if (groups && !preview) {
    await Promise.race([failure.promise,checkGroupView(page,url,queries)]);
    assert.deepEqual(errors,[]);
  } else await Promise.race([failure.promise,preview ? once(page,'close') : exercise(page,url,queries,paths,errors)]);
} finally {
  await browser?.close();
  if (server?.pid && server.exitCode === null) { const stop=once(server,'exit'); server.kill(); await stop; }
  assert.equal(dirname(tmp),parent);
  assert.equal(realpathSync(tmp),tmp);
  rmSync(tmp,{ recursive:true });
}

async function exercise(page,url,queries,paths,errors) {
  const shot = async name => {
    if (process.env.SCREEN_DIR) await page.screenshot({path:join(process.env.SCREEN_DIR,`smart-${name}.png`)});
  };
  const fits = async () => assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await createSavedViews(page,url);
  await savedLink(page,'剧组会话').click();
  const group = page.locator('.view-group').filter({hasText:'纸月剧场道具组'});
  await group.waitFor();
  const grouped = queries.at(-1);
  assert.deepEqual(grouped.group.by,['ChatMessage.group']);
  assert.deepEqual(grouped.group.sort,[{ field:'$count',dir:'desc' }]);
  assert.deepEqual(grouped.sort,[{ field:'ChatMessage.position',dir:'asc' }]);
  assert.equal(grouped.presentation,undefined);
  await page.reload();
  await group.waitFor();
  await savedLink(page,'剧组会话').waitFor();
  assert.equal(await savedLink(page,'剧组会话').getAttribute('aria-current'),'page');
  assert.deepEqual(queries.at(-1),grouped);
  await group.click();
  const messages = page.locator('.yapsb-message');
  await messages.nth(1).waitFor();
  const drilled = queries.at(-1);
  assert.deepEqual(drilled.select,grouped.select);
  assert.equal(drilled.filters[0].field,'ChatMessage.group');
  assert.deepEqual(drilled.sort,grouped.sort);
  assert.equal(queries.filter(q=>q.class==='ChatMessage' && !q.group).length,1);
  assert.equal(paths.has('/api/get'),false);
  const first = messages.first();
  assert.deepEqual(await first.locator('.yapsb-bubble :is(.yapsb-markdown,.yapsb-file)').allTextContents(),
    ['请提前半小时试灯。','TXT道具代码.txt','请提前半小时试灯。']);
  await shot('messages');
  assert.deepEqual(reads,[]);
  assert.equal(await page.evaluate(()=>typeof window.readSyntheticOriginal),demo ? 'function' : 'undefined');
  await checkPreviews({page,first,shot,reads,localPicker,fits,owners});
  await page.setViewportSize({width:360,height:780});
  await fits();
  await shot('mobile');
  await page.setViewportSize({width:1240,height:820});
  await page.click('#table');
  await page.locator('.projection-table tbody tr').first().waitFor();
  assert.deepEqual(queries.at(-1),drilled);
  await page.click('#grid');
  await messages.nth(1).waitFor();
  assert.deepEqual(queries.at(-1),drilled);
  const before = page.url();
  const missing = new URL(before);
  const params = new URLSearchParams(missing.hash.slice(2));
  params.set('view',JSON.stringify({record:{renderer:'not.installed'}}));
  missing.hash='?'+params;
  await page.goto(missing.href);
  await page.locator('.projection-grid .record dl').first().waitFor();
  assert.deepEqual(queries.at(-1),drilled);
  await page.goto(before);
  await messages.nth(1).waitFor();
  await first.locator('.yapsb-bubble .entity-link').nth(1).click();
  await page.locator('#detail .yapsb-file').waitFor();
  await page.goBack();
  await messages.nth(1).waitFor();
  await savedLink(page,'舞台资料集').click();
  await page.locator('.view-record .record-open').last().click();
  await page.locator('.yapsb-entries li').nth(1).waitFor();
  assert.deepEqual(await page.locator('.yapsb-entries code').allTextContents(),['-5','33']);
  await page.goBack();
  await savedLink(page,'剧场手记').click();
  await page.locator('.yapsb-article').first().waitFor();
  await page.click('#select');
  const picker = page.locator('[aria-label="记录展示"]');
  await picker.selectOption('');
  await page.click('.select-apply');
  await page.locator('.projection-list dl').first().waitFor();
  await page.click('#select');
  const count = queries.length;
  await picker.selectOption('yapsb.article');
  await shot('editor');
  await page.keyboard.press('Escape');
  assert.equal(queries.length,count);
  await page.click('#select');
  await picker.selectOption('yapsb.article');
  await page.click('.select-apply');
  await page.locator('.yapsb-article').first().waitFor();
  await page.click('#select');
  await page.uncheck('input[value=body]');
  await page.click('.select-apply');
  await page.locator('.projection-list dl').first().waitFor();
  assert.equal(queries.at(-1).select.body,undefined);
  assert.equal(await page.locator('.yapsb-article').count(),0);
  assert.equal(await page.locator('#saved-list a[aria-current=page]').count(),0);
  await page.goto(url.href+'#?type=Identity');
  await page.locator('.record.schema-row').first().waitFor();
  await page.click('#select');
  await picker.selectOption('yapsb.room-label');
  await page.click('.select-apply');
  await page.locator('.yapsb-members .yapsb-identity').first().waitFor();
  assert.equal(queries.at(-1).select.members.field,'Identity.members[].identity');
  await page.locator('.view-record > .yapsb-identity').filter({hasText:'纸月剧场道具组'}).waitFor();
  await savedLink(page,'剧组会话').click();
  await group.waitFor();
  assert.deepEqual(queries.at(-1),grouped);
  // Customize a fresh query independently of the saved view.
  await page.goto(url.href+'#?type=ChatMessage');
  await page.locator('.record.schema-row').first().waitFor();
  await page.click('#select');
  await picker.selectOption('yapsb.bubble');
  await page.click('.select-expand[value=parts]');
  await page.selectOption('[aria-label="关联项布局"]','grid');
  await page.click('.select-apply');
  await page.locator('.yapsb-bubble .view-grid').first().waitFor();
  assert.deepEqual(queries.at(-1).select,grouped.select);
  assert.deepEqual(queries.at(-1).sort,[]);
  const manual = page.url();
  await page.reload();
  await page.locator('.yapsb-bubble .view-grid').first().waitFor();
  assert.equal(page.url(),manual);
  await saveView(page,'网格内容');
  await page.click('#select');
  await page.click('.select-expand[value=sender]');
  await page.selectOption('[aria-label="关联项展示"]','sb.stack');
  await page.selectOption('.select-row:has(input[value=name]) .view-picker','sb.badge');
  await page.click('.select-apply');
  await page.locator('.yapsb-byline .view-badge').filter({hasText:'道具组'}).first().waitFor();
  assert.deepEqual(queries.at(-1).select,grouped.select);
  await fits();
  if (thumbnails) {
    assert.deepEqual(covers,[]);
    await checkGallery({page,covers,reads,shot,queries});
  }
  assert.deepEqual([...paths].sort(),['/api/get','/api/model','/api/query','/api/saved']);
  assert.deepEqual(errors,[]);
  if (gateway) {
    // Losing access on a user-initiated preview must clear the page, not reload.
    const before = page.url();
    denyPreview = true;
    await page.locator('.yapsb-bubble .yapsb-preview').first().click();
    await page.locator('#connect').waitFor();
    assert.equal(await page.locator('.sb-preview, #result > *').count(),0);
    assert.equal(page.url(),before);
    assert.deepEqual(errors,[`403 ${new URL('/preview',url)}`]);
  }
  console.log(`PASS: empty sidebar, saved views, mixed content, verified previews, responsive layouts, field drafts, fallback, sparse entries; localPicker=${localPicker}, gateway=${gateway}`);
}
