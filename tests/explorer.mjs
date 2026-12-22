// Real, unmodified Stuffbase Web, with the test browser supplying static
// assets from the pinned commit. The read protocol runs over real HTTP.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { once } from 'node:events';
import { mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright-core');
const project = fileURLToPath(new URL('../', import.meta.url));
const exe = process.env.YAPSB_BIN || resolve(project, 'target/release/yapsb');
const web = process.env.STUFFBASE_WEB || resolve(project,'../stuffbase-web');
const revision = readFileSync(resolve(project,'stuffbase-web.rev'),'utf8').trim();
assert.match(revision, /^[0-9a-f]{40}$/);
const files = new Map();
for (const path of execFileSync('git',['-C',web,'ls-tree','-r','--name-only',revision,'public/'],{encoding:'utf8'}).trim().split('\n')) {
  assert.match(path,/^public\/[a-z-]+\.(html|css|js)$/);
  files.set(path.slice(6),execFileSync('git',['-C',web,'show',`${revision}:${path}`]));
}
const parent = realpathSync(tmpdir());
const work = mkdtempSync(resolve(parent,'ys-demo-'));
const saved = mkdtempSync(resolve(parent,'ys-views-'));
const env = { PATH:process.env.PATH, HOME:work, TMPDIR:work };
const cli = (args,input) => JSON.parse(execFileSync(exe,['-C',work,...args],{env,input}));
let server,browser;
try {
  cli(['init']);
  const digest = cli(['put','-','--ext','txt'],'abc');
  assert.match(digest,/^[a-f0-9]{64}\.txt$/);
  const receipt = cli(['import', resolve(project,'examples/library.json')]);
  assert.equal(receipt.created,9);
  const file = cli(['source','demo/stage/files','props']);
  assert.equal(cli(['get',String(file)]).data.blob,digest);
  server = spawn(exe,['-C',work,'serve','--port','0','--saved-queries',saved],{env,stdio:['ignore','pipe','inherit']});
  const [line] = await Promise.race([once(server.stdout,'data'),once(server,'exit').then(()=>{throw Error('server exited');})]);
  const url = new URL(line.toString().trim());
  assert.equal(url.hostname,'127.0.0.1');
  browser = await chromium.launch({executablePath:process.env.BROWSER_EXE,args:['--disable-gpu']});
  const page = await browser.newPage({viewport:{width:1280,height:860}});
  const errors=[],calls=new Set();
  page.setDefaultTimeout(8000);
  page.on('pageerror', e=>errors.push(e.message));
  await page.route('**/*', route=>{
    const path = new URL(route.request().url());
    if(path.origin !== url.origin) return route.abort();
    if(path.pathname.startsWith('/api/')) { calls.add(path.pathname); return route.continue(); }
    const asset = path.pathname==='/'?'/index.html':path.pathname;
    assert.ok(files.has(asset));
    return route.fulfill({body:files.get(asset),contentType:asset.endsWith('.js')?'text/javascript':asset.endsWith('.css')?'text/css':'text/html'});
  });
  await page.goto(url.href);
  await page.locator('.record').nth(8).waitFor();
  const select = async type => {
    await page.click('#type');
    await page.click(`#tree .pick[data-class="${type}"]`);
  };
  await select('File');
  await page.locator(`.record[data-id="${file}"] .record-open`).click();
  await page.locator('#detail').getByText(digest,{exact:true}).first().waitFor();
  await page.locator('#detail summary').first().click();
  await page.locator('#detail').getByText('demo/stage/files',{exact:true}).waitFor();
  if(process.env.SCREEN_DIR)await page.screenshot({path:resolve(process.env.SCREEN_DIR,'source.png')});
  const back = page.getByRole('button',{name:'后退',exact:true});
  assert.equal(await page.locator('#heading').innerText(),`#${file}`);
  await back.click();
  await select('Chat');
  await page.locator('.record[data-type="Chat"] .record-open').click();
  await page.locator('#detail details:not(.schema-relations details) > summary').last().click();
  await page.locator('#detail a[data-id="8"]').click();
  await page.locator('#detail article[data-id="8"]').waitFor();
  await back.click();
  await page.locator('#detail article:not([data-id="8"])').waitFor();
  await back.click();
  await select('Base');
  await page.locator('.record').nth(8).waitFor();
  await page.click('#group');
  await page.click('#group-fields [value="Base.sources[].name"]');
  await page.keyboard.press('Escape');
  await page.locator('.bucket').first().waitFor();
  await page.click('#grid');
  await page.locator('.bucket .schema-face').first().waitFor();
  await page.locator('.bucket').first().click();
  await page.locator('.record').first().waitFor();
  await page.goto(url.href+'#?type=Identity');
  await page.locator('.record[data-type="Identity"]').first().waitFor();
  await page.click('#select');
  await page.check('#select-editor input[value="Identity.name"]');
  await page.check('#select-editor input[value="<Record.creator[Message].count"]');
  await page.click('#select-editor .select-expand[value="<Record.creator[Message]"]');
  await page.check('#select-editor input[value="Message.body"]');
  await page.click('.select-apply');
  await page.click('#table');
  await page.locator('.projection table .projection-total').first().waitFor();
  const before = page.url();
  await page.click('#save-query');
  await page.fill('#saved-name','Identity messages');
  await page.click('#saved-submit');
  await page.locator('#saved-list a[aria-current="page"]').waitFor();
  await page.reload();
  await page.locator('#save-query[aria-pressed=true]').waitFor();
  await select('Chat');
  await page.locator('#save-query[aria-pressed=false]').waitFor();
  await page.click('#saved-list a');
  await page.locator('.projection table .projection-total').first().waitFor();
  assert.equal(page.url(),before);
  // Use the stock UI and protocol. Grouping by a link must not replace the
  // root type, fetch sample bodies, or drop record fields and chronology.
  const key = '<Chat.messages[Chat]';
  const group = {by:[key],select:{
    '参与者':{field:key,select:{'成员':{field:'Chat.participants',limit:20,select:{'姓名':'Identity.name'}}}},
    '消息数':'$count'},sort:[{field:'$count',dir:'desc'}]};
  const projection = {'发送者':'Record.creator>Identity.name','时间':'Record.created','正文':'Message.body'};
  const order = [{field:'Record.created',dir:'asc'}];
  const query = {class:'ChatMessage',filters:[],group,select:projection,sort:order,offset:0};
  const res = await fetch(new URL('/api/saved',url), {method:'POST',
    headers:{'Content-Type':'application/json','X-Stuffbase-Action':'saved'},
    body:JSON.stringify({action:'save',name:'按会话浏览',query,layout:'list'})});
  assert.equal(res.status,200);
  await page.reload();
  await page.setViewportSize({width:360,height:780});
  await page.click('#menu');
  const [groups] = await Promise.all([
    page.waitForResponse(r=>r.url().endsWith('/api/query') && r.request().postDataJSON().group?.by?.includes(key)),
    page.locator('#saved-list a').filter({hasText:'按会话浏览'}).click(),
  ]);
  const folder = (await groups.json()).groups[0];
  assert.equal(folder.data['消息数'],1);
  assert.equal(folder.samples,undefined);
  assert.equal(folder.data['参与者'].data['成员'].items[0].data['姓名'],'道具组');
  const match = page.locator('.bucket').filter({hasText:'道具组'});
  await match.waitFor();
  if(process.env.SCREEN_DIR)await page.screenshot({path:resolve(process.env.SCREEN_DIR,'folder.png')});
  const [members] = await Promise.all([page.waitForResponse(r=>r.url().endsWith('/api/query')),match.click()]);
  const body = members.request().postDataJSON();
  assert.equal(body.class,'ChatMessage');
  assert.equal(body.group,undefined);
  assert.deepEqual(body.filters,folder.filters);
  assert.deepEqual(body.select,projection);
  assert.deepEqual(body.sort,order);
  await page.locator('.projection-list .record[data-id="8"]').waitFor();
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  if(process.env.SCREEN_DIR)await page.screenshot({path:resolve(process.env.SCREEN_DIR,'members.png')});
  await page.goBack();
  await match.waitFor();
  await page.click('#flat');
  await page.locator('.projection-list .record').waitFor();
  assert.equal(new URLSearchParams(new URL(page.url()).hash.slice(2)).has('group'),false);
  assert.deepEqual([...calls].sort(),['/api/get','/api/model','/api/query','/api/saved']);
  assert.deepEqual(errors,[]);
  console.log('PASS: pinned explorer, inherited sources, binary digest, chat links, grouping, reverse Message select, persisted query and URL replay');
} finally {
  await browser?.close();
  if(server?.pid && server.exitCode===null){const exit=once(server,'close');server.kill();await exit;}
  assert.equal(dirname(work),parent);
  assert.equal(realpathSync(work),work);
  rmSync(work,{recursive:true});
  assert.equal(dirname(saved),parent);
  assert.equal(realpathSync(saved),saved);
  rmSync(saved,{recursive:true});
}
