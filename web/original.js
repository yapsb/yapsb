// Only callers that know the domain field can construct a resource reference.
// A filename-shaped tag or source ID is not an original.
const original = /^([a-f0-9]{64})\.([a-z0-9_-]{1,190})$/;

export function reference(key, id, title, position) {
  const match = typeof key === 'string' && original.exec(key);
  if (!match) throw Error('原件键无效');
  if (Number.isSafeInteger(id)) id = String(id);
  return { key, id, title:title || `未命名 · ${key.slice(0,8)}`, extension:match[2], position };
}

// readOriginal is a capability provided by the authenticated host. No URL,
// storage path or workspace can be selected by the query or saved view.
export function originalReader(readOriginal) {
  return async ({ key, id, extension },{ signal, maxBytes, chooseFile, fail, deny }) => {
    const match = typeof key === 'string' && original.exec(key);
    if (!match || match[2] !== extension) fail('原件键无效。');
    if (!globalThis.crypto?.subtle) fail('此环境无法核验原件，请使用 HTTPS 或本机安全上下文。');
    signal.throwIfAborted();
    let blob;
    if (readOriginal) {
      blob = await readOriginal(key,{ signal, maxBytes, id, deny });
    } else {
      blob = await chooseFile(`选择与这份记录对应的 .${extension} 原件。仅在此浏览器中核验和预览，不上传文件。`);
      signal.throwIfAborted();
      if (!blob.name.toLowerCase().endsWith(`.${extension}`)) fail('文件扩展名与原件键不一致。');
    }
    signal.throwIfAborted();
    if (!(blob instanceof Blob)) fail('未能取得原件。');
    if (blob.size > maxBytes) fail(`原件超过本次预览上限（${maxBytes / 1048576} MiB）。`);
    const bytes = new Uint8Array(await blob.arrayBuffer());
    signal.throwIfAborted();
    const digest = new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));
    signal.throwIfAborted();
    const hash = Array.from(digest,n=>n.toString(16).padStart(2,'0')).join('');
    if (hash !== match[1]) fail('文件内容与记录的 SHA-256 不一致，已停止预览。');
    return bytes;
  };
}

export function previewButton({ el, preview }, entries, index = 0, label = '预览') {
  const action = el('button','yapsb-preview',label);
  action.type = 'button';
  action.setAttribute('aria-label',`预览 ${entries[index].title}`);
  action.setAttribute('aria-haspopup','dialog');
  action.onclick = () => preview(entries,index);
  return action;
}

// Keep provenance visible and distinct from the attached file's contents.
export function sourceOriginal(key,ctx,info) {
  const row = ctx.el('span','view-row');
  row.append(ctx.el('code','view-code',key));
  if (ctx.preview) row.append(previewButton(ctx,[reference(key,info?.item?.id,'来源原件')],0,'预览来源原件'));
  return row;
}
