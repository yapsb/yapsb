import test from 'node:test';
import assert from 'node:assert/strict';
import { originalReader, reference } from './original.js';

const digest = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';
const ref = reference(`${digest}.txt`,'9007199254740993','文稿','-5');
const context = { signal:new AbortController().signal,maxBytes:3,fail:message=>{ throw Error(message); } };

test('only a complete key with matching extension can reach the provider',async()=>{
  for (const key of [digest,`../${ref.key}`,`${digest}.TXT`,`${digest}.txt.html`,`${digest}.${'a'.repeat(191)}`])
    assert.throws(()=>reference(key));
  const keys = [];
  const deny = () => assert.fail('unexpected denial');
  const read = originalReader(async (key,options)=>{
    keys.push(key);
    assert.deepEqual(options,{maxBytes:3,signal:context.signal,id:'9007199254740993',deny});
    return new Blob(['abc'],{type:'text/html'});
  });
  await assert.rejects(read({...ref,extension:'md'},context),/原件键/);
  assert.deepEqual(await read(ref,{...context,deny}),Uint8Array.of(97,98,99));
  assert.deepEqual(keys,[ref.key]);
});

test('check size before buffering and reject corrupt content even from a host',async()=>{
  const blob = new Blob(['abcd']);
  blob.arrayBuffer = () => assert.fail('oversized file must not be read');
  await assert.rejects(originalReader(()=>blob)(ref,context),/上限/);
  await assert.rejects(originalReader(()=>new Blob(['xyz']))(ref,context),/SHA-256/);
  await assert.rejects(originalReader(()=>null)(ref,context),/未能取得/);
});

test('a cancelled preview neither starts new reads nor buffers late results',async()=>{
  const controller = new AbortController();
  const options = {...context,signal:controller.signal};
  const late = Promise.withResolvers();
  const attempt = originalReader(()=>late.promise)(ref,options);
  controller.abort();
  const blob = new Blob(['abc']);
  blob.arrayBuffer = () => assert.fail('cancelled');
  late.resolve(blob);
  await assert.rejects(attempt,{name:'AbortError'});
  await assert.rejects(originalReader(()=>assert.fail('called'))(ref,options),{name:'AbortError'});
});

test('local verification accepts a descriptive filename but not the same bytes under another extension',async()=>{
  const choose = name => originalReader()(ref,{...context,chooseFile:()=>new File(['abc'],name)});
  assert.deepEqual(await choose('本地副本.TXT'),Uint8Array.of(97,98,99));
  await assert.rejects(choose('本地副本.md'),/扩展名/);
});
