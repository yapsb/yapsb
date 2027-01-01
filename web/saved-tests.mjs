// Playwright only. Build views in the editor against the test's private server.
import assert from 'node:assert/strict';

export function savedLink(page,name) {
  return page.locator('#saved-list').getByRole('link',{name,exact:true});
}

export async function saveView(page,name) {
  await page.click('#save-query');
  await page.fill('#saved-name',name);
  const [response] = await Promise.all([
    page.waitForResponse(r=>r.url().endsWith('/api/saved') && r.request().method() === 'POST'),
    page.click('#saved-submit'),
  ]);
  assert.ok(response.ok());
  const payload = response.request().postDataJSON();
  assert.equal(payload.name,name);
  assert.ok(payload.presentation);
  await savedLink(page,name).waitFor();
  assert.equal(await savedLink(page,name).getAttribute('aria-current'),'page');
}

export async function createSavedViews(page,url) {
  async function edit(type,renderer,name,group) {
    const params = new URLSearchParams({type});
    if (group) {
      params.set('group',JSON.stringify({by:['ChatMessage.group'],sort:[{field:'$count',dir:'desc'}]}));
      params.set('sort',JSON.stringify([{field:'ChatMessage.position',dir:'asc'}]));
    }
    await page.goto(`${url}#?${params}`);
    await page.locator(group ? '.bucket' : '.record.schema-row').first().waitFor();
    await page.click('#select');
    if (group) {
      await page.selectOption('[aria-label="集合展示"]',group);
      await page.locator('#select-editor').getByRole('button',{name:'记录',exact:true}).click();
    }
    await page.selectOption('[aria-label="记录展示"]',renderer);
    await page.click('.select-apply');
    await page.locator(group ? '.view-group' : '.view-record').first().waitFor();
    await saveView(page,name);
  }
  await edit('FileCollection','yapsb.collection','舞台资料集');
  await edit('Writing','yapsb.article','剧场手记');
  await edit('File','yapsb.file','剧场文件');
  await edit('ChatMessage','yapsb.bubble','剧组会话','yapsb.conversation');
  // Start a fresh page without a view in its URL. Only the server can supply links.
  const [response] = await Promise.all([
    page.waitForResponse(r=>r.url().endsWith('/api/saved') && r.request().method() === 'GET'),
    page.goto(url.href),
  ]);
  const { items } = await response.json();
  assert.equal(items.length,4);
  await page.locator('.schema-row').first().waitFor();
  for (const { name } of items) await savedLink(page,name).waitFor();
  assert.equal(await page.locator('#sidebar a:not(#saved-list a)').count(),0);
  assert.equal(await page.locator('#saved-list a').count(),items.length);
}
