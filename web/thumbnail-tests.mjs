// Private synthetic workspace only. Exercise the real preview process, including
// its owner checks, cache and codecs, rather than returning fixture originals.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { savedLink, saveView } from './saved-tests.mjs';

export function thumbnailGateway({bin,work,env,cache},request) {
  const body = JSON.stringify(request);
  const head = ['CONTENT_LENGTH',String(Buffer.byteLength(body)),'SCGI','1','REQUEST_METHOD','POST',
    'CONTENT_TYPE','application/json','PREVIEW_ACTION','preview',''].join('\0');
  return new Promise((resolve,reject)=>{
    const child = execFile(bin,['-C',work,'preview-scgi'],{
      env:{...env,YAPSB_THUMBNAIL_CACHE:cache},encoding:'buffer',timeout:15000,maxBuffer:263168,
    },(err,out)=>{
      if (err) return reject(err);
      const end = out.indexOf('\r\n\r\n');
      const headers = out.toString('ascii',0,end);
      if (end < 0 || !headers.startsWith('Status: 200 OK\r\nContent-Type: image/jpeg\r\n'))
        return reject(Error('Thumbnail generation failed: '+request.key.split('.')[1]));
      resolve(out.subarray(end+4));
    });
    child.stdin.end(`${Buffer.byteLength(head)}:${head},${body}`);
  });
}

export async function checkGallery({page,covers,reads,shot,queries}) {
  const before = page.url(), originals = reads.length;
  await savedLink(page,'剧场文件').click();
  await page.locator('.view-record .yapsb-file').first().waitFor();
  await page.click('#grid');
  await page.locator('.projection-grid .yapsb-file').first().waitFor();
  assert.deepEqual(covers,[]);
  await page.click('#select');
  await page.selectOption('[aria-label="记录展示"]','yapsb.media');
  await page.click('.select-apply');
  await page.locator('.projection-grid .yapsb-media').first().waitFor();
  await saveView(page,'分镜画廊');
  await savedLink(page,'剧场文件').click();
  await page.locator('.projection-list .yapsb-file').first().waitFor();
  await savedLink(page,'分镜画廊').click();
  const rows = page.locator('.projection-grid .view-record');
  const first = rows.filter({hasText:'纸月初升.png'}).first();
  const last = rows.filter({hasText:'分镜 12'});
  const image = row=>row.locator('.sb-thumb-image:visible');
  await image(first).waitFor();
  const lastId = await last.getAttribute('data-id');
  assert.ok(!covers.includes(lastId),'offscreen item should not be loaded');
  assert.equal(reads.length,originals);
  assert.deepEqual(queries.at(-1).select,{blob:'File.blob',title:'Content.title'});
  const src = await image(first).getAttribute('src');
  assert.ok(await image(first).evaluate(img=>img.naturalWidth<=480 && img.naturalHeight<=480));
  if (process.env.PDFJS_DIST) await image(rows.filter({hasText:'舞美手册.pdf'})).waitFor();
  await image(rows.filter({hasText:'试音.wav'})).waitFor();
  if (process.env.FFMPEG_BIN) {
    const video = rows.filter({hasText:'短片.webm'});
    await image(video).waitFor();
    await video.locator('.sb-thumb-play').waitFor();
    assert.equal(await page.locator('video,audio').count(),0);
  }
  await shot('gallery');
  await last.scrollIntoViewIfNeeded();
  await image(last).waitFor();
  assert.ok(covers.includes(lastId));
  assert.equal(reads.length,originals);
  await first.locator('img').waitFor({state:'detached'});
  assert.equal(await page.evaluate(async url=>fetch(url).then(()=>true,()=>false),src),false);
  await last.locator('.sb-thumbnail').click();
  await page.locator('.sb-preview .preview-image').waitFor();
  assert.equal(reads.length,originals+1);
  await page.keyboard.press('Escape');
  await page.setViewportSize({width:360,height:740});
  await page.evaluate(()=>window.scrollTo(0,0));
  await image(first).waitFor();
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth <= innerWidth));
  const [left,right] = await rows.evaluateAll(nodes=>nodes.slice(0,2).map(n=>n.getBoundingClientRect().toJSON()));
  assert.equal(left.top,right.top);
  assert.ok(left.right < right.left);
  await shot('gallery-mobile');
  await page.setViewportSize({width:1240,height:820});
  await savedLink(page,'舞台资料集').click();
  await page.locator('.view-record .record-open').last().click();
  assert.equal(await page.locator('.sb-thumbnail').count(),0);
  await page.getByText('显示缩略图',{exact:true}).click();
  await image(page.locator('.yapsb-entries')).waitFor();
  await page.locator('.yapsb-entries .sb-thumbnail').click();
  await page.locator('.sb-preview .preview-image').waitFor();
  assert.match(await page.locator('.preview-info').textContent(),/位置 -5/);
  await page.keyboard.press('Escape');
  await page.getByText('返回清单',{exact:true}).click();
  await page.locator('.sb-thumb-image').waitFor({state:'detached'});
  await page.goto(before);
  await page.locator('.yapsb-message').first().waitFor();
  console.log('PASS: lazy gallery, real SCGI derivatives, offscreen release, explicit original and collection navigation');
}
