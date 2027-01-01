import assert from 'node:assert/strict';
import { join } from 'node:path';

// Enough distinct times to require multiple adaptive cuts after the first drill.
export function groupFixtures(cli,bindings) {
  const creator = String(bindings.find(b=>b.key === 'crew').id);
  const entities = Array.from({length:1600},(_,i)=>({
    key:`draft-${i}`,type:'Writing',sources:[{name:'demo/group-views',id:String(i)}],
    data:{content:{record:{creator,tags:['分组演练'],
      created:new Date(Date.UTC(2020,0,i+1)).toISOString().slice(0,10)}},body:`排练手记 ${i}`},
  }));
  assert.equal(cli(['import','-'],JSON.stringify({version:3,entities})).created,entities.length);
}

export async function checkGroupView(page,url,queries) {
  const by = ['Record.creator','Record.created'];
  const filters = [{field:'Record.tags',op:'eq',value:'分组演练'}];
  const params = new URLSearchParams({type:'Writing',filters:JSON.stringify(filters),
    group:JSON.stringify({by,sort:[{field:'$count',dir:'desc'}]}),
    sort:JSON.stringify([{field:'Record.created',dir:'asc'}]),
    select:JSON.stringify({body:'Writing.body'}),
    view:JSON.stringify({record:{renderer:'yapsb.body'}})});
  const query = async action => {
    const [response] = await Promise.all([page.waitForResponse(r=>r.url().endsWith('/api/query')),action()]);
    assert.equal(response.status(),200);
    return response.json();
  };
  const shot = async name => {
    if (process.env.SCREEN_DIR) await page.screenshot({path:join(process.env.SCREEN_DIR,`groups-${name}.png`)});
  };
  await page.locator('.schema-row').first().waitFor();
  await query(()=>page.goto(`${url}#?${params}`));
  await page.locator('.bucket').first().waitFor();
  await page.click('#select');
  const picker = page.locator('[aria-label="集合展示"]');
  await picker.selectOption('yapsb.by-creator');
  const mixed = await query(()=>page.click('.select-apply'));
  const initial = queries.at(-1);
  assert.deepEqual(initial.group.by,by);
  assert.deepEqual(initial.group.select.creator,{field:by[0],select:{name:'Identity.name',account:'Identity.value'}});
  assert.equal(Object.keys(initial.group.select).length,3);
  const first = page.locator('.view-group').first();
  await first.locator('.yapsb-identity').waitFor();
  assert.equal(await page.textContent('#dimension strong'),'按署名、时间分组');
  assert.equal(await page.textContent('.group-volume'),`${mixed.groups.length} 组`);
  await page.mouse.move(0,0);
  await shot('mixed');
  const original = page.url();
  const grouped = await query(()=>first.click());
  const drilled = queries.at(-1);
  assert.equal(grouped.grouped,true);
  assert.deepEqual(drilled.filters,[...filters,...mixed.groups[0].filters]);
  assert.deepEqual(drilled.group.by,[by[1]]);
  assert.deepEqual(drilled.group.select,{[by[1]]:by[1],$count:'$count'});
  assert.deepEqual(drilled.select,initial.select);
  assert.deepEqual(drilled.sort,initial.sort);
  await first.locator('.view-badge').waitFor();
  assert.equal(await first.locator('.yapsb-identity,.view-related,.projection-null').count(),0);
  assert.equal(await page.textContent('#dimension strong'),'按时间分组');
  assert.equal(await page.locator('#dimension button').count(),0);
  const summary = await page.textContent('#summary');
  await page.mouse.move(0,0);
  await shot('range');
  await page.click('#theme');
  await shot('night');
  for (const width of [320,390,861,1240]) {
    await page.setViewportSize({width,height:820});
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    if (width <= 390) {
      assert.match(await page.locator('#menu').getAttribute('aria-label'),/3 项筛选/);
      if (width === 390) await shot('mobile');
      await page.click('#menu');
      assert.ok(await page.locator('#sidebar').evaluate(n=>n.scrollWidth<=n.clientWidth));
      if (width === 390) await shot('filters');
    }
    assert.ok(await page.locator('#chips .filter-value').evaluateAll(ns=>ns.length === 3 && ns.every(n=>n.clientHeight > 0 && n.scrollHeight<=n.clientHeight+1)));
    if (width <= 390) await page.click('#close-menu');
  }
  await page.click('#theme');
  assert.deepEqual(queries.at(-1),drilled);
  const rangeUrl = page.url();
  await page.click('#select');
  assert.equal(await picker.inputValue(),'yapsb.by-creator');
  assert.doesNotMatch(await page.locator('#select-editor').textContent(),/不可用/);
  await page.keyboard.press('Escape');
  await page.click('#save-query');
  await page.fill('#saved-name','范围内手记');
  await page.click('#saved-submit');
  await page.locator('#saved-list a[aria-current=page]').waitFor();
  await query(()=>page.goBack());
  await first.locator('.yapsb-identity').waitFor();
  assert.equal(page.url(),original);
  assert.deepEqual(queries.at(-1),initial);
  await query(()=>page.goForward());
  await first.locator('.view-badge').waitFor();
  assert.equal(page.url(),rangeUrl);
  assert.deepEqual(queries.at(-1),drilled);
  assert.equal(await page.textContent('#summary'),summary);
  await query(()=>page.goBack());
  await first.locator('.yapsb-identity').waitFor();
  await query(()=>page.click('#saved-list a'));
  await first.locator('.view-badge').waitFor();
  assert.equal(page.url(),rangeUrl);
  assert.equal(await page.textContent('#summary'),summary);
  assert.deepEqual(queries.at(-1),drilled);
  for (let n=0;n<8;n++) {
    const result = await query(()=>first.click());
    assert.deepEqual(queries.at(-1).select,initial.select);
    if (!result.grouped) {
      await page.locator('.yapsb-body').first().waitFor();
      assert.equal(await page.locator('.view-group').count(),0);
      return console.log('PASS: creator + time → time only → records, including Back, Forward and saved replay');
    }
  }
  assert.fail('expected terminal record page');
}
