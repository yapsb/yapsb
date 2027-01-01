import test from 'node:test';
import assert from 'node:assert/strict';
import { assemble } from './assemble.mjs';
import { nativeMedia, readOriginal, readThumbnail } from './gateway.js';
import { originalReader, reference } from './original.js';

const key = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.txt';
const id = '9223372036854775807';
const options = { id, signal:new AbortController().signal, maxBytes:3 };
const binary = { 'Content-Type':'application/octet-stream' };
const fail = message => { throw Error(message); };

test('assembly cannot mix the demo binding with the gateway',()=>{
  assert.throws(()=>assemble(undefined,{demo:true,gateway:true}),/不能同时/);
  assert.throws(()=>assemble(undefined,{thumbnails:true}),/gateway/);
  assert.throws(()=>assemble(undefined,{nativeMedia:true}),/gateway/);
});

test('native addresses cover only explicit slots, not source keys or labels',()=>{
  const entry = reference(key,id,'untrusted/title');
  assert.equal(nativeMedia.url(entry,'view'),undefined);
  assert.equal(nativeMedia.url({...entry,slot:'file'},'thumbnail'),`/media/${id}/file/thumbnail`);
  for (const position of [0,'-5','9223372036854775807','-9223372036854775808']) {
    assert.equal(nativeMedia.url({...entry,slot:'entry',position},'download'),`/media/${id}/entry/${position}/download`);
  }
  for (const position of [undefined,'-0','01','../2','9223372036854775808',Number.MAX_SAFE_INTEGER+1])
    assert.equal(nativeMedia.url({...entry,slot:'entry',position},'view'),undefined);
  assert.equal(nativeMedia.url({...entry,slot:'file',id:'../3'},'view'),undefined);
  assert.equal(nativeMedia.url({...entry,slot:'file'},'//example.invalid'),undefined);
});

test('broken images coalesce access checks and never revoke a different page',async t=>{
  const deny = t.mock.fn();
  const fetch = t.mock.method(globalThis,'fetch',async()=>new Response(null,{status:200}));
  const check = signal=>nativeMedia.checkAccess({signal,deny});
  await Promise.all([check(options.signal),check(options.signal)]);
  assert.equal(fetch.mock.callCount(),1);
  assert.equal(fetch.mock.calls[0].arguments[0],'/api/model');
  assert.equal(deny.mock.callCount(),0);
  fetch.mock.mockImplementation(async()=>new Response(null,{status:401}));
  const previous = new AbortController();
  const stale = check(previous.signal);
  previous.abort();
  await stale;
  assert.equal(deny.mock.callCount(),0);
  await check(options.signal);
  assert.equal(deny.mock.callCount(),1);
});

test('thumbnails request a bounded variant, never fall back to originals, and stop on denial',async t=>{
  const jpeg = Uint8Array.of(255,216,255,1,255,217);
  const headers = {'Content-Type':'image/jpeg'};
  const fetch = t.mock.method(globalThis,'fetch',async()=>new Response(jpeg,{headers}));
  const entry = {id,key:key.replace('.txt','.png')};
  const deny = t.mock.fn();
  const load = () => readThumbnail(entry,{signal:options.signal,deny});
  const blob = await load();
  assert.equal(blob.type,'image/jpeg');
  assert.deepEqual(new Uint8Array(await blob.arrayBuffer()),jpeg);
  const [url,request] = fetch.mock.calls[0].arguments;
  assert.equal(url,'/preview');
  assert.deepEqual(JSON.parse(request.body),{...entry,variant:'thumbnail',maxBytes:262144});
  for (const respond of [()=>new Response(jpeg,{headers:binary}),()=>new Response('not jpeg',{headers}),
    ()=>new Response(jpeg,{headers:{...headers,'Content-Length':'262145'}}),()=>new Response(null,{status:401})]) {
    fetch.mock.mockImplementation(respond);
    await assert.rejects(load());
  }
  assert.equal(fetch.mock.callCount(),5);
  assert.equal(deny.mock.callCount(),1);
});

test('preview POST only sends the exact owner, key and limit; the reader still verifies SHA-256',async t=>{
  const fetch = t.mock.method(globalThis,'fetch',async()=>new Response('abc',{ headers:binary }));
  const read = originalReader(readOriginal);
  const ref = reference(key,id,'not sent','-5');
  assert.deepEqual(await read(ref,{...options,fail}),Uint8Array.of(97,98,99));
  const [url,request] = fetch.mock.calls[0].arguments;
  assert.equal(url,'/preview');
  assert.equal(request.method,'POST');
  assert.equal(request.cache,'no-store');
  assert.equal(request.mode,'same-origin');
  assert.equal(request.credentials,'same-origin');
  assert.equal(request.redirect,'error');
  assert.equal(request.referrerPolicy,'origin');
  assert.ok(request.signal instanceof AbortSignal);
  assert.deepEqual(request.headers,{'Content-Type':'application/json','X-Stuffbase-Action':'preview'});
  assert.deepEqual(JSON.parse(request.body),{id,key,maxBytes:3});
  fetch.mock.mockImplementation(async()=>new Response('bad',{headers:binary}));
  await assert.rejects(read(ref,{...options,fail}),/SHA-256/);
});

test('read chunked thumbnails and originals in browsers without stream async iteration',async t=>{
  const jpeg = Uint8Array.of(255,216,255,1,255,217);
  const streams = [];
  t.mock.method(globalThis,'fetch',async(_,{body})=>{
    const thumb = JSON.parse(body).variant === 'thumbnail';
    const bytes = thumb ? jpeg : Uint8Array.of(97,98,99);
    const stream = new ReadableStream({start(controller) {
      controller.enqueue(bytes.subarray(0,1));
      controller.enqueue(bytes.subarray(1));
      controller.close();
    }});
    Object.defineProperty(stream,Symbol.asyncIterator,{value:undefined});
    streams.push(stream);
    return new Response(stream,{headers:thumb ? {'Content-Type':'image/jpeg'} : binary});
  });
  const blob = await readThumbnail({id,key:key.replace('.txt','.png')},options);
  assert.deepEqual(new Uint8Array(await blob.arrayBuffer()),jpeg);
  const read = originalReader(readOriginal);
  assert.deepEqual(await read(reference(key,id),{...options,fail}),Uint8Array.of(97,98,99));
  assert.deepEqual(streams.map(stream=>stream.locked),[false,false]);
});

test('invalid or ambiguous identifiers and bounds do not start a request',async t=>{
  const fetch = t.mock.method(globalThis,'fetch',()=>assert.fail('unexpected request'));
  assert.equal(reference(key,123).id,'123');
  for (const id of [undefined,null,1,Number.MAX_SAFE_INTEGER+1,'0','01','-1','1.5','1e3','+1',' 1','9223372036854775808'])
    await assert.rejects(readOriginal(key,{...options,id}));
  for (const maxBytes of [0,-1,1.5,NaN,Infinity,'3',32*1024*1024+1])
    await assert.rejects(readOriginal(key,{...options,maxBytes}));
  for (const bad of [null,key.slice(0,64),`../${key}`,key.toUpperCase()])
    await assert.rejects(readOriginal(bad,options));
  await assert.rejects(readOriginal(key,{...options,signal:AbortSignal.abort()}),{name:'AbortError'});
  assert.equal(fetch.mock.callCount(),0);
});

test('denials clear access, and server and network errors are never reflected',async t=>{
  const fetch = t.mock.method(globalThis,'fetch',()=>{throw Error('sensitive');});
  const deny = t.mock.fn();
  const check = () => assert.rejects(readOriginal(key,{...options,deny}),{message:'无法读取原件。'});
  await check();
  for (const status of [401,403,404,500,206]) {
    fetch.mock.mockImplementation(async()=>new Response('sensitive',{status,headers:binary}));
    await check();
  }
  assert.equal(deny.mock.callCount(),2);
});

test('reject wrong media type, missing body and dishonest or oversized lengths',async t=>{
  const fetch = t.mock.method(globalThis,'fetch');
  for (const headers of [{},{'Content-Type':'text/html'},{'Content-Type':'application/octet-stream-evil'},
      ...['4','3.5','2','-1'].map(length=>({...binary,'Content-Length':length}))]) {
    fetch.mock.mockImplementation(async()=>new Response('abc',{headers}));
    await assert.rejects(readOriginal(key,options));
  }
  fetch.mock.mockImplementation(async()=>new Response(null,{headers:binary}));
  await assert.rejects(readOriginal(key,options));
});

test('stop an unbounded stream at the first chunk crossing the byte ceiling',async t=>{
  let pulls = 0, cancelled = false;
  const body = new ReadableStream({
    pull(controller) { pulls++; controller.enqueue(Uint8Array.of(1,2)); },
    cancel() { cancelled = true; },
  },{highWaterMark:0});
  t.mock.method(globalThis,'fetch',async()=>new Response(body,{headers:binary}));
  await assert.rejects(readOriginal(key,options));
  assert.equal(pulls,2);
  assert.equal(cancelled,true);
});

test('user cancellation and the total timeout both stop an in-flight body',async t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  t.mock.method(globalThis,'fetch',async(_,{signal})=>new Response(new ReadableStream({
    start(controller) { signal.addEventListener('abort',()=>controller.error(signal.reason),{once:true}); },
  }),{headers:binary}));
  const caller = new AbortController();
  const pending = readOriginal(key,{...options,signal:caller.signal});
  await Promise.resolve();
  caller.abort();
  await assert.rejects(pending,{name:'AbortError'});
  const timed = readOriginal(key,options);
  await Promise.resolve();
  t.mock.timers.tick(30000);
  await assert.rejects(timed,{message:'无法读取原件。'});
  assert.equal(options.signal.aborted,false);
});
