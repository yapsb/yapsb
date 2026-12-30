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
  assert.equal(receipt.created,12);
  const increment = cli(['import',resolve(project,'examples/increment.yaml'),'--format','yaml']);
  assert.equal(increment.created,2);
  assert.equal(increment.existing,2);
  const ids = Object.fromEntries([...receipt.bindings,...increment.bindings].map(({key,id})=>[key,id]));
  const {chat:room,msg:message,'new-message':next} = ids;
  // Reuse the work in a second-level reply: body references and root posts now differ.
  const nested = cli(['local','-'],JSON.stringify({type:'Post',data:{
    body:String(ids.text),reply_to:String(ids.comment),
  }}));
  const total = receipt.created + increment.created + 1;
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
  await page.locator('.record').nth(total-1).waitFor();
  const select = async type => {
    await page.click('#type');
    await page.click(`#tree .pick[data-class="${type}"]`);
  };
  await select('File');
  await page.locator(`.record[data-id="${file}"] .record-open`).click();
  await page.locator('#detail').getByText(digest,{exact:true}).first().waitFor();
  await page.locator('#detail [title="Content.title"] + dd').getByText('道具代码.txt',{exact:true}).waitFor();
  await page.locator('#detail [title="Record.tags"] + dd summary').click();
  await page.locator('#detail').getByText('排练',{exact:true}).waitFor();
  await page.locator('#detail [title="Base.sources"] + dd summary').click();
  await page.locator('#detail').getByText('demo/stage/files',{exact:true}).waitFor();
  if(process.env.SCREEN_DIR)await page.screenshot({path:resolve(process.env.SCREEN_DIR,'source.png')});
  const back = page.getByRole('button',{name:'后退',exact:true});
  assert.equal(await page.locator('#heading').innerText(),`#${file}`);
  await back.click();
  await select('ChatMessage');
  await page.locator(`.record[data-type="ChatMessage"][data-id="${message}"] .record-open`).click();
  await page.locator(`#detail a[data-id="${room}"]:not(.schema-relations a)`).click();
  await page.locator(`#detail article[data-id="${room}"]`).waitFor();
  await back.click();
  await page.locator(`#detail article[data-id="${message}"]`).waitFor();
  await back.click();
  await select('Base');
  await page.locator('.record').nth(total-1).waitFor();
  await page.click('#group');
  await page.click('#group-fields [value="Base.sources[].name"]');
  await page.keyboard.press('Escape');
  await page.locator('.bucket').first().waitFor();
  await page.click('#grid');
  await page.locator('.bucket .schema-face').first().waitFor();
  await page.locator('.bucket').first().click();
  await page.locator('.record').first().waitFor();
  // A single body link supports a scalar path. Mixed lists require a typed expansion.
  const writings = field => ({field,class:'Writing',select:{'原文':'Writing.body'}});
  const showOne = async (type,id,text,select,filters=[]) => {
    const [response] = await Promise.all([
      page.waitForResponse(r=>r.url().endsWith('/api/query') && r.request().postDataJSON().class===type),
      page.goto(url.href+'#?'+new URLSearchParams({type,select:JSON.stringify(select),filters:JSON.stringify(filters)})),
    ]);
    assert.equal(response.status(),200);
    const result = await response.json();
    assert.equal(result.total,1);
    assert.equal(result.items[0].id,id);
    const rows = page.locator('.projection-list .record');
    await page.locator(`.projection-list .record[data-type="${type}"][data-id="${id}"]`).filter({hasText:text}).waitFor();
    assert.deepEqual(await rows.evaluateAll(list=>list.map(row=>row.dataset.id)),[String(id)]);
    return result.items[0].data;
  };
  await showOne('Email',ids.mail,'道具按幕次编码。',{'正文':'Email.body>Writing.body'});
  const rootPost = {field:'Post.reply_to',op:'missing'};
  const reply = {field:'Post.reply_to',op:'present'};
  const postFields = {'正文':'Post.body>Writing.body','父帖':'Post.reply_to','附件数':'Post.attachments.count',
    '直接回复数':'<Post.reply_to[Post].count',
    '直接回复':{field:'<Post.reply_to[Post]',select:{'正文':'Post.body>Writing.body'}}};
  const root = await showOne('Post',ids.post,'开幕前检查',postFields,[rootPost]);
  assert.equal(root['父帖'],null);
  assert.equal(root['附件数'],1);
  assert.equal(root['直接回复数'],1);
  assert.deepEqual(root['直接回复'].items,[{id:ids.comment,type:'Post',data:{'正文':'第一幕的纸月已经挂好。'}}]);
  await page.locator('.projection-list').getByText('第一幕的纸月已经挂好。',{exact:true}).waitFor();
  const child = await showOne('Post',ids.comment,'第一幕的纸月已经挂好。',postFields,
    [{field:'Post.reply_to',op:'eq',value:String(ids.post)}]);
  assert.equal(child['父帖'],String(ids.post));
  assert.equal(child['附件数'],0);
  assert.equal(child['直接回复数'],1);
  assert.deepEqual(child['直接回复'].items.map(item=>item.id),[nested]);
  // Find published works, not reply-only texts. A root match does not narrow the
  // scalar backlink count; only filters on the relation narrow its total and items.
  const published = ['<ChatMessage.contents[ChatMessage]','<Email.body[Email]']
    .map(key=>({field:`${key}.count`,op:'eq',value:'0'}));
  published.push({field:'<Post.body[Post]>Post.reply_to',op:'missing'});
  const workData = await showOne('Writing',ids.text,'开幕前检查',{
    '标题':'Content.title','正文':'Writing.body','帖子数':'<Post.body[Post].count',
    '主帖':{field:'<Post.body[Post]',filters:[rootPost],select:{'直接回复数':'<Post.reply_to[Post].count'}},
    '回复':{field:'<Post.body[Post]',filters:[reply],select:{'父帖':'Post.reply_to'}},
  },published);
  assert.equal(workData['帖子数'],2);
  assert.equal(workData['主帖'].total,1);
  assert.deepEqual(workData['主帖'].items,[{id:ids.post,type:'Post',data:{'直接回复数':1}}]);
  assert.equal(workData['回复'].total,1);
  assert.deepEqual(workData['回复'].items,[{id:nested,type:'Post',data:{'父帖':String(ids.comment)}}]);
  await page.locator(`.projection-list a[data-id="${ids.post}"]`).waitFor();
  await page.locator(`.projection-list a[data-id="${nested}"]`).waitFor();
  await page.goto(url.href+'#?type=Identity');
  await page.locator('.record[data-type="Identity"]').first().waitFor();
  await page.click('#select');
  await page.check('#select-editor input[value="Identity.name"]');
  await page.check('#select-editor input[value="<Record.creator[ChatMessage].count"]');
  await page.click('#select-editor .select-expand[value="<Record.creator[ChatMessage]"]');
  await page.click('#select-editor .select-expand[value="ChatMessage.contents"]');
  await page.selectOption('#select-editor .select-class','Writing');
  await page.check('#select-editor input[value="Writing.body"]');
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
  await select('ChatMessage');
  await page.locator('#save-query[aria-pressed=false]').waitFor();
  await page.click('#saved-list a');
  await page.locator('.projection table .projection-total').first().waitFor();
  await page.locator('.projection table').getByText('第二幕改用纸船。',{exact:true}).waitFor();
  assert.equal(page.url(),before);
  // Use the stock UI and protocol. Grouping by a link must not replace the
  // root type, fetch sample bodies, or drop record fields and chronology.
  const key = 'ChatMessage.group';
  const group = {by:[key],select:{
    '会话':{field:key,select:{'名称':'Identity.name',
      '成员':{field:'Identity.members[].identity',limit:20,select:{'姓名':'Identity.name'}}}},
    '消息数':'$count'},sort:[{field:'$count',dir:'desc'}]};
  const projection = {'发送者':'Record.creator>Identity.name','时间':'Record.created',
    '正文':writings('ChatMessage.contents'),
    '内容':{field:'ChatMessage.contents',select:{'标题':'Content.title'}},
    '位置':'ChatMessage.position'};
  const order = [{field:'ChatMessage.position',dir:'asc'}];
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
  assert.equal(folder.data['消息数'],2);
  assert.equal(folder.samples,undefined);
  assert.deepEqual(folder.filters,[{field:key,op:'eq',value:String(room)}]);
  const identity = folder.data['会话'];
  assert.equal(identity.id,room);
  assert.equal(identity.type,'Identity');
  assert.equal(identity.data['名称'],'纸月剧场道具组');
  assert.equal(identity.data['成员'].total,1);
  assert.equal(identity.data['成员'].items[0].data['姓名'],'道具组');
  const match = page.locator('.bucket').filter({hasText:'纸月剧场道具组'});
  await match.waitFor();
  if(process.env.SCREEN_DIR)await page.screenshot({path:resolve(process.env.SCREEN_DIR,'folder.png')});
  const [members] = await Promise.all([page.waitForResponse(r=>r.url().endsWith('/api/query')),match.click()]);
  const body = members.request().postDataJSON();
  assert.equal(body.class,'ChatMessage');
  assert.equal(body.group,undefined);
  assert.deepEqual(body.filters,folder.filters);
  assert.deepEqual(body.select,projection);
  assert.deepEqual(body.sort,order);
  // Equal timestamps must not collapse messages or replace their source order.
  const {items} = await members.json();
  assert.deepEqual(items.map(row=>[row.id,row.data['位置']]),[
    [message,'09225076104054775808'],[next,'09225076104054775809'],
  ]);
  assert.equal(items[0].data['时间'],items[1].data['时间']);
  // Narrowing to Writing skips files but preserves repeated positions, not just distinct IDs.
  const firstBody = {id:ids['msg-body'],type:'Writing',data:{'原文':'请提前半小时试灯。'}};
  const nextBody = {id:ids['new-body'],type:'Writing',data:{'原文':'第二幕改用纸船。'}};
  assert.deepEqual(items.map(row=>row.data['正文'].items),[[firstBody,firstBody],[nextBody]]);
  assert.deepEqual(items[0].data['内容'].items.map(item=>item.id),[firstBody.id,file,firstBody.id]);
  assert.equal(items[0].data['内容'].items[1].data['标题'],'道具代码.txt');
  await page.locator(`.projection-list .record[data-id="${message}"]`).getByText(firstBody.data['原文'],{exact:true}).first().waitFor();
  await page.locator(`.projection-list .record[data-id="${next}"]`).getByText(nextBody.data['原文'],{exact:true}).waitFor();
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  if(process.env.SCREEN_DIR)await page.screenshot({path:resolve(process.env.SCREEN_DIR,'members.png')});
  await page.goBack();
  await match.waitFor();
  await page.click('#flat');
  await page.locator('.projection-list .record').nth(1).waitFor();
  assert.equal(new URLSearchParams(new URL(page.url()).hash.slice(2)).has('group'),false);
  assert.deepEqual([...calls].sort(),['/api/get','/api/model','/api/query','/api/saved']);
  assert.deepEqual(errors,[]);
  console.log('PASS: pinned explorer, inherited sources and tags, binary digest, linked bodies, published works, direct replies, filtered Post backlinks, group links, members, position order, reverse ChatMessage select, persisted query and URL replay');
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
