// Test-only synthetic bytes. Not included in the assembled browser.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { savedLink } from './saved-tests.mjs';

export async function fixtures({ browser, put, cli, blob }) {
  const file = (title,blob) => cli(['local','-'],JSON.stringify({type:'File',data:{content:{title},blob}}));
  const art = await browser.newPage({viewport:{width:1080,height:600}});
  await art.setContent(`<style>
    body{margin:0;background:#103b43;color:#ffedcd;font:24px system-ui}
    main{position:relative;height:600px;overflow:hidden;break-after:page}
    section{position:absolute;inset:0;background:linear-gradient(145deg,#113a44,#1c6068 62%,#eeae73)}
    i,b{position:absolute;display:block;border-radius:50%} i{width:272px;height:272px;top:72px;right:144px;background:#ffe3ad}
    b{width:1520px;height:700px;left:-280px;top:318px;background:#286970;transform:rotate(-8deg)}
    b+b{top:380px;background:#12535d;transform:rotate(13deg)} b+b+b{top:445px;background:#0c3842;transform:rotate(-9deg)}
    aside{position:absolute;top:95px;left:72px;letter-spacing:.18em;font-size:17px}
    h1{margin:18px 0;font:600 68px serif;letter-spacing:.12em} small{font-size:17px}
    main+main{background:#f8efd9;color:#123a41;break-after:auto;padding:80px;box-sizing:border-box}
  </style><main><section></section><i></i><b></b><b></b><b></b><aside>纸月剧场　/　舞美设计<h1>纸月初升</h1><small>第一幕　·　远山与海</small></aside></main>`);
  const cover = put('png',await art.screenshot());
  file('纸月初升.png',cover);
  if (process.env.PDFJS_DIST) {
    await art.evaluate(()=>document.body.append(Object.assign(document.createElement('main'),{textContent:'02 / 第二幕　纸船出发'})));
    file('舞美手册.pdf',put('pdf',await art.pdf({width:'1080px',height:'600px',printBackground:true})));
  }
  await art.close();
  const wav = Buffer.alloc(44+16000);
  wav.write('RIFF'); wav.writeUInt32LE(wav.length-8,4); wav.write('WAVEfmt ',8);
  wav.writeUInt32LE(16,16); wav.writeUInt16LE(1,20); wav.writeUInt16LE(1,22);
  wav.writeUInt32LE(8000,24); wav.writeUInt32LE(16000,28); wav.writeUInt16LE(2,32);
  wav.writeUInt16LE(16,34); wav.write('data',36); wav.writeUInt32LE(wav.length-44,40);
  for (let i=0;i<8000;i++) {
    const amplitude = 18000 * Math.sin(i*Math.PI/2000)**2 * Math.cos(i*Math.PI/1250)**2;
    wav.writeInt16LE(Math.round(amplitude*Math.sin(i*Math.PI*440/4000)),44+2*i);
  }
  file('试音.wav',put('wav',wav));
  if (process.env.FFMPEG_BIN) file('短片.webm',put('webm',execFileSync(process.env.FFMPEG_BIN,
    ['-nostdin','-loglevel','error','-f','lavfi','-i','gradients=s=320x240:r=8:c0=0x154b63:c1=0xf0ad74:x0=0:y0=20:x1=300:y1=170',
      '-t','0.5','-pix_fmt','yuv420p','-c:v','libvpx','-f','webm','-'])));
  file('示例.bin',put('bin','not a preview'));
  const id = cli(['local','-'],JSON.stringify({type:'FileCollection',data:{content:{title:'第一幕舞台资料'},entries:{positioned:[
    {position:'-5',value:{title:'第一幕 · 纸月初升',blob:cover}}, {position:'33',value:{title:'道具代码',blob}},
  ]}}}));
  return {id:String(id),key:cover};
}

export function gatewayFixtures({cli,put,bindings,collection,blob}) {
  const ids = Object.fromEntries(bindings.map(({key,id})=>[key,String(id)]));
  // Reuse the same blob with different owners. Source.original is deliberately
  // distinct from both the Writing's inline file and the File's blob.
  const original = put('txt','synthetic writing source');
  const result = cli(['import','-'],JSON.stringify({version:3,entities:[
    {key:'note',type:'Writing',sources:[{name:'demo/preview',id:'source',original}],
      data:{content:{title:'舞台记录'},body:`![道具照片](blob:${blob})`}},
    {key:'message',type:'ChatMessage',sources:[{name:'demo/preview',id:'message'}],
      data:{group:ids.chat,position:'09225076104054775810',contents:['@note']}},
  ]}));
  const note = String(result.bindings.find(b=>b.key === 'note').id);
  return {collection,file:{id:ids.props,key:blob},writing:{id:note,key:blob},source:{id:note,key:original}};
}

export async function checkPreviews({page,first,shot,reads,localPicker,fits,owners}) {
  const url = page.url();
  const dialog = page.locator('.sb-preview');
  const close = async () => {
    await dialog.locator('.preview-close').click();
    await dialog.waitFor({state:'detached'});
  };
  const text = dialog.locator('.preview-text');
  const checkText = async (button,expected,content='abc') => {
    const count = reads.length;
    await button.click();
    await text.waitFor();
    assert.equal(await text.textContent(),content);
    assert.deepEqual(reads.slice(count),[expected]);
    await close();
  };
  await first.locator('.yapsb-bubble .yapsb-preview').click();
  if (localPicker) {
    const pick = (name,body) => dialog.locator('input').setInputFiles({ name, mimeType:'text/plain',buffer:Buffer.from(body) });
    await pick('道具代码.txt','changed');
    await dialog.getByText(/SHA-256/).waitFor();
    assert.equal(await text.count(),0);
    await dialog.getByText('重试').click();
    await pick('道具代码.md','abc');
    await dialog.getByText(/扩展名/).waitFor();
    await dialog.getByText('重试').click();
    await pick('道具代码.txt','abc');
  }
  await text.waitFor();
  assert.equal(await text.textContent(),'abc');
  assert.equal(reads.length,localPicker ? 0 : 1);
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'detached'});
  assert.equal(page.url(),url);
  if (localPicker) return;
  if (owners) {
    assert.deepEqual(reads,[owners.file]);
    await checkText(page.locator('.yapsb-bubble .yapsb-markdown .yapsb-preview'),owners.writing);
  }
  // Open saved queries and return without losing the original drill-down.
  await savedLink(page,'舞台资料集').click();
  await page.locator('.view-record .record-open').last().click();
  const entries = page.locator('.yapsb-entries');
  await entries.locator('.yapsb-preview').first().click();
  await dialog.getByText('放大',{exact:true}).waitFor();
  assert.match(await dialog.locator('.preview-info').textContent(),/位置 -5/);
  await shot('image');
  const img = dialog.locator('img');
  const src = await img.getAttribute('src');
  assert.ok(src.startsWith('blob:'));
  await dialog.getByText('放大',{exact:true}).click();
  assert.ok(Number(await img.getAttribute('width')) > 0);
  await dialog.getByText('适应',{exact:true}).click();
  await page.setViewportSize({width:360,height:740});
  await fits();
  await shot('image-mobile');
  await page.setViewportSize({width:1240,height:820});
  await page.keyboard.press('ArrowRight');
  await text.waitFor();
  assert.match(await dialog.locator('.preview-info').textContent(),/位置 33/);
  assert.equal(await page.evaluate(async url=>fetch(url).then(()=>true,()=>false),src),false);
  await page.keyboard.press('ArrowLeft');
  await img.waitFor();
  if (owners) assert.deepEqual(reads.slice(2),[
    owners.collection,{id:owners.collection.id,key:owners.file.key},owners.collection,
  ]);
  await page.goBack();
  await dialog.waitFor({state:'detached'});
  await savedLink(page,'剧场文件').click();
  const show = name => page.locator('.view-record').filter({hasText:name}).locator('.yapsb-preview').click();
  const before = reads.length;
  await show('示例.bin');
  await dialog.getByText(/未读取文件/).waitFor();
  assert.equal(reads.length,before);
  await close();
  for (const [name,kind] of [['试音.wav','audio'],['短片.webm','video']]) {
    if (kind === 'video' && !process.env.FFMPEG_BIN) continue;
    await show(name);
    await page.waitForFunction(tag=>document.querySelector(`.sb-preview ${tag}`)?.readyState >= 1,kind);
    assert.ok(await dialog.locator(kind).evaluate(node=>node.controls && node.paused));
    await close();
  }
  if (process.env.PDFJS_DIST) {
    await show('舞美手册.pdf');
    const canvas = dialog.locator('canvas');
    await canvas.waitFor({timeout:15000});
    assert.equal(await dialog.locator('.pdf-page').textContent(),'1 / 2');
    await shot('pdf');
    await dialog.getByText('下一页').click();
    await dialog.locator('canvas[aria-label="PDF 第 2 页"]').waitFor();
    await close();
  }
  await page.locator('.view-record').filter({hasText:'道具代码.txt'}).locator('.record-open').click();
  if (owners) await checkText(page.locator('#detail .yapsb-file-action .yapsb-preview'),owners.file);
  await page.locator('#detail [title="Base.sources"] + dd summary').click();
  await page.locator('#detail .yapsb-preview').filter({hasText:'预览来源原件'}).click();
  await text.waitFor();
  await close();
  await savedLink(page,'剧场手记').click();
  await page.locator('.yapsb-markdown .yapsb-preview').first().click();
  await text.waitFor();
  await close();
  if (owners) {
    const record = page.locator('.view-record').filter({hasText:'舞台记录'});
    await checkText(record.locator('.yapsb-preview'),owners.writing);
    await record.locator('.record-open').click();
    await checkText(page.locator('#detail .yapsb-markdown .yapsb-preview'),owners.writing);
    await page.locator('#detail [title="Base.sources"] + dd summary').click();
    await checkText(page.locator('#detail .yapsb-preview').filter({hasText:'预览来源原件'}),owners.source,'synthetic writing source');
    const scalar = new URLSearchParams({type:'File',select:JSON.stringify({blob:'File.blob'}),
      view:JSON.stringify({record:{fields:{blob:{renderer:'yapsb.preview'}}}})});
    await page.goto(new URL('#?'+scalar,url).href);
    await checkText(page.locator('.yapsb-file-action').filter({has:page.locator(`[title="${owners.file.key}"]`)})
      .locator('.yapsb-preview'),owners.file);
  }
  await page.goto(url);
  await first.waitFor();
  // A delayed provider cannot resurrect a preview after its owner loses access.
  const calls = await page.evaluate(async()=>{
    const {createPreview} = await import('/preview.js');
    const owner = new AbortController();
    const delayed = Promise.withResolvers();
    let renders = 0, stopped = false;
    const open = createPreview({ read:(_,ctx)=>{
      ctx.signal.addEventListener('abort',()=>{ stopped = true; });
      return delayed.promise;
    }, viewers:[{extensions:['test'],render(){renders++;}}] });
    const el = (tag,cls='',text='')=>Object.assign(document.createElement(tag),{className:cls,textContent:text});
    const button = (text,onclick)=>Object.assign(el('button','',text),{onclick});
    open([{title:'temporary',extension:'test'}],0,{signal:owner.signal,el,button});
    owner.abort();
    delayed.resolve(Uint8Array.of(1));
    await delayed.promise;
    return {renders,stopped,visible:!!document.querySelector('.sb-preview')};
  });
  assert.deepEqual(calls,{renders:0,stopped:true,visible:false});
}
