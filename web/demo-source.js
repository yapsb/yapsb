// Only included by the isolated Playwright demo, never the standalone site.
export async function readOriginal(key,{ signal, maxBytes }) {
  const encoded = await window.readSyntheticOriginal(key,maxBytes);
  signal.throwIfAborted();
  return new Blob([Uint8Array.from(atob(encoded),ch=>ch.charCodeAt(0))]);
}
