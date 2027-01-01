import { reference } from './original.js';

// Only the trusted entry point opts in. The server must independently check
// access to the entity and its reference to this exact original.
export async function readOriginal(key,{ signal, maxBytes, id, deny }) {
  return fetchPreview({ id,key,maxBytes },'application/octet-stream',{signal,deny});
}

export async function readThumbnail({id,key},{signal,deny}) {
  return fetchPreview({id,key,maxBytes:256*1024,variant:'thumbnail'},'image/jpeg',{signal,deny});
}

async function fetchPreview(body,mime,{signal,deny}) {
  const {key,id,maxBytes} = body;
  signal.throwIfAborted();
  reference(key,id);
  if (typeof id !== 'string' || !/^[1-9][0-9]{0,18}$/.test(id) || BigInt(id) > 9223372036854775807n ||
      !Number.isSafeInteger(maxBytes) || maxBytes < 1 || maxBytes > 32*1024*1024)
    throw Error('原件预览参数无效。');

  const controller = new AbortController();
  const timer = setTimeout(()=>controller.abort(),30000);
  const request = AbortSignal.any([signal,controller.signal]);
  try {
    const response = await fetch('/preview',{
      method:'POST', mode:'same-origin', credentials:'same-origin', redirect:'error',
      cache:'no-store', referrerPolicy:'origin', signal:request,
      headers:{ 'Content-Type':'application/json', 'X-Stuffbase-Action':'preview' },
      body:JSON.stringify(body),
    });
    request.throwIfAborted();
    if (response.status === 401 || response.status === 403) deny?.();
    if (response.status !== 200 || response.headers.get('content-type')?.toLowerCase() !== mime)
      throw Error();
    const length = response.headers.get('content-length');
    if (length !== null && (!/^[0-9]+$/.test(length) || Number(length) > maxBytes)) throw Error();
    // Bound the decoded stream even if Content-Length is missing or inaccurate.
    const bytes = new Uint8Array(length === null ? maxBytes : Number(length));
    let size = 0;
    // WebKit can expose a response stream without an async iterator.
    const reader = response.body.getReader();
    try {
      for (;;) {
        const {done,value:chunk} = await reader.read();
        request.throwIfAborted();
        if (done) break;
        if (chunk.byteLength > bytes.length - size) throw Error();
        bytes.set(chunk,size);
        size += chunk.byteLength;
      }
    } catch (error) {
      reader.cancel().catch(()=>{});
      throw error;
    } finally {
      reader.releaseLock();
    }
    if (length !== null && size !== bytes.length) throw Error();
    if (mime === 'image/jpeg' && (size < 5 || bytes[0] !== 255 || bytes[1] !== 216 || bytes[2] !== 255 ||
        bytes[size-2] !== 255 || bytes[size-1] !== 217)) throw Error();
    return new Blob([bytes.subarray(0,size)],{type:mime});
  } catch {
    signal.throwIfAborted();
    // No HTTP error pages, redirect targets or transport details in the UI.
    throw Error('无法读取原件。');
  } finally {
    clearTimeout(timer);
    controller.abort();
  }
}
