'use strict';
// Capture/freeze/replay through the server functions. Memory filesystem and
// response harness derived from airflow-workspace-transport 13de5a82.
async function test({server, model, torch, urls, createHash, AbortController}) {
  let assertions = 0;
  function check(condition, message) {
    if (!condition) throw Error(message);
    assertions++;
  }
  async function rejects(fn, expected) {
    try { await fn(); }
    catch (e) { check(e.message.includes(expected), String(e)); return; }
    throw Error("expected " + expected);
  }
  const digest = b => createHash("sha256").update(b).digest("hex");

  const disk = new Map();
  const read = p => {
    if (!disk.has(p)) throw Error("no file " + p);
    return disk.get(p);
  };
  let handles = 0;
  const fs = {
    existsSync:p => disk.has(p), mkdirSync(){},
    readFileSync:read, writeFileSync:(p,v) => disk.set(p,v),
    renameSync(a,b) { disk.set(b,read(a)); disk.delete(a); },
    statSync:p => ({size:read(p).length}),
    readdirSync:d => [...disk.keys()].filter(p => p.startsWith(d+"/")).map(p => p.slice(d.length+1)),
    createReadStream:(p, opts) => [opts ? read(p).subarray(opts.start,opts.end+1) : read(p)],
    createWriteStream:p => p,
    rmSync:p => disk.delete(p),
    promises:{async open(p) {
      handles++;
      return {
        async read(buf,off,n,pos) {
          const part = read(p).subarray(pos,pos+n);
          buf.set(part,off);
          return {bytesRead:part.length};
        },
        async close() { handles--; }
      };
    }}
  };


  const origin = new Map();
  let originCalls = 0, now = 0;
  function instance(mode, snapshot) {
    const deps = {
      "./torch.cjs":torch, "./model.cjs":model,
      "node:fs":fs, "node:path":{join:(...a) => a.join("/")},
      "node:crypto":{createHash}, "node:http2":{constants:{NGHTTP2_CANCEL:8}},
      "node:timers/promises":{setTimeout:async ms => { now += ms; }},
      "node:stream/promises":{pipeline:async (res,p) => disk.set(p,res.body)},
      "node:events":{async once(obj, event) {
        if (event === "response") return [obj.response];
        if (event === "finish") return new Promise(resolve => { obj.end = resolve; });
        throw Error(event);
      }},
      "node:https":{request({hostname,path,method,headers}) {
        check(mode === 'capture', 'replay attempted upstream');
        const k = JSON.stringify(model.representation(path, {host:hostname,...headers}, method));
        check(origin.has(k), 'unexpected forwarded request ' + k);
        const [statusCode, h, body] = origin.get(k);
        return {setTimeout(){}, on(){}, end(){ originCalls++; },
          response:{statusCode, headers:h, body, destroy(){}}};
      }}
    };
    const i = server.indexOf("\nload().then(");
    check(i >= 0, "server startup marker");
    const source = server.slice(0,i).replace(/^#!.*\n/, "");
    return new Function("require","process","performance","Buffer","AbortController",
      source + "\nreturn {load, lookup, handle, events, invalid, idFor}")(
      name => deps[name], {argv:["node","server",mode,"fixture"],env:{SNAPSHOT_SHA:snapshot}},
      {now:() => now}, {allocUnsafe:n => new Uint8Array(n)}, AbortController
    );
  }


  const [index, r2] = torch.hosts;
  const listing = '/whl/cpu/torch/';
  const path = '/whl/cpu/torch-2.14.0%2Bcpu-cp314-cp314-linux_x86_64.whl';
  const rep = (h = {}, m = 'GET', p = path, host = r2) =>
    model.representation(p, {host, ...h}, m);

  for (const url of urls) {
    const [, host, file] = /^https:\/\/([^/]+)(.*)$/.exec(url);
    for (const suffix of ['', '.metadata']) {
      const r = rep({}, 'GET', file + suffix, host);
      check(r[0] === host && r[1] === file + suffix, 'lock URL changed');
    }
  }
  check(rep({'user-agent':'uv',range:'bytes=-1'})[3].range === 'bytes=-1', 'Range removed');
  check(JSON.stringify(rep({range:'a',accept:'b'})) ===
    JSON.stringify(rep({accept:'b',range:'a'})), 'key depends on header order');
  check(rep({},'GET',path.replace('%2B','+'))[1] !== path, 'filename normalized');
  for (const h of [{authorization:'secret'},{cookie:'c'},{'x-unknown':'1'}]) {
    await rejects(() => rep(h), 'header');
  }
  await rejects(() => rep({}, 'POST'), 'route');
  await rejects(() => rep({}, 'GET', path, r2 + '.invalid'), 'anonymous');
  await rejects(() => rep({':authority':index}), 'Authority mismatch');
  for (const bad of [listing, path+'?x=1', path+'/..', path.replace('%2B','%2F'),
    '/whl/cu128/torch/', '/whl/cpu/unlisted/']) await rejects(() => rep({}, 'GET', bad), 'route');

  const wheel = Uint8Array.from({length:300123}, (_,i) => (i ^ (i >> 7)) & 255);
  const etag = '"comma,tag"', total = String(wheel.length), empty = new Uint8Array();
  const base = {etag, date:'Tue, 15 Sep 2026 00:00:00 GMT', age:'17',
    'last-modified':'Wed, 02 Sep 2026 00:00:00 GMT', vary:'Accept-Encoding'};
  function add(rep, status, headers = {}, body = empty) {
    origin.set(JSON.stringify(rep), [status, {...base,...headers}, body]);
  }
  function partial(range, a, b) {
    add(rep({range}), 206, {'content-range':'bytes '+a+'-'+(b-1)+'/'+total,
      'content-length':String(b-a)}, wheel.subarray(a,b));
  }
  partial('bytes=-65536', wheel.length-65536, wheel.length);
  partial('bytes=0-12', 0, 13);
  partial('bytes=5-9', 5, 10);
  partial('bytes=9-20', 9, 21);
  add(rep({range:'bytes='+total+'-'}), 416, {'content-range':'bytes */'+total});
  add(rep({},'HEAD'), 200, {'content-length':total,'accept-ranges':'bytes'});
  add(rep({range:'bytes=5-9','if-range':'"old"'}), 200, {}, wheel);
  add(rep({'if-none-match':'"old", W/'+etag}), 304);
  add(rep({'if-modified-since':base['last-modified']}), 304);
  add(rep({},'GET','/whl/cpu/torch',index), 301, {location:listing});
  add(rep({},'GET',listing,index), 200, {'content-type':'text/html'}, Uint8Array.of(60,97,62));
  add(rep({},'GET',path+'.metadata'), 404);
  const capture = instance('capture');
  await capture.load();
  for (const key of origin.keys()) {
    const r = JSON.parse(key), id = capture.idFor(r);
    const [a,b] = await Promise.all([capture.lookup(r,id),capture.lookup(r,id)]);
    check(a === b, 'duplicate concurrent capture');
  }
  check(originCalls === origin.size, 'capture count');

  const snapshot = await instance('freeze').load();
  await rejects(() => instance('replay','wrong').load(), 'SNAPSHOT_SHA');
  const file = 'fixture/blobs/'+digest(wheel);
  const damaged = wheel.slice(); damaged[6] ^= 1;
  disk.set(file, damaged);
  await rejects(() => instance('replay',snapshot).load(), 'Corrupt blob');
  disk.set(file, wheel);
  const overlapHash = (blob, a, b) => digest(read('fixture/blobs/'+blob).subarray(a,b));
  async function mutant(which, edit, reason) {
    const rows = JSON.parse(read('fixture/manifest.json')).filter(r => r.status !== 200);
    edit(rows.find(which));
    await rejects(() => torch.validate(rows, overlapHash), reason);
  }
  const part = r => r.rep[3].range === 'bytes=5-9';
  await mutant(part, r => r.headers.etag = '"drift"', 'entity changed');
  await mutant(part, r => delete r.headers.etag, 'Unverifiable');
  await mutant(part, r => r.headers['content-length'] = '6', 'Length');
  await mutant(part, r => {
    const bytes = wheel.slice(5,10); bytes[2] ^= 1;
    disk.set('fixture/blobs/'+digest(bytes), bytes);
    r.blob = digest(bytes);
  }, 'Overlapping');
  await mutant(r => r.status === 304, r => r.rep[3] = {'if-none-match':'"wrong"'}, 'matching');
  await mutant(part, r => r.headers.vary = '*', 'Vary');

  const replay = instance('replay',snapshot);
  await replay.load();
  const run = async (rep, [status, expectedHeaders, expected]) => {
    const [host, path, method, h] = rep;
    const req = {method,headers:{':authority':host,...h},url:path,on(){return this}};
    const chunks = [];
    const res = {on(){return this},flushHeaders(){},destroy(){},
      writeHead(status,h) { this.status=status; this.headers=h; },
      write(buf) { chunks.push(buf); return true; }};
    await replay.handle(req,res);
    check(!replay.invalid.length, JSON.stringify(replay.invalid));
    check(res.status === status, "status "+res.status);
    check(!handles, "unclosed file");
    const joined = new Uint8Array(chunks.reduce((n,b) => n + b.length,0));
    let pos = 0;
    for (const part of chunks) { joined.set(part,pos); pos += part.length; }
    check(digest(joined) === digest(expected), "body differs");
    const e = replay.events.at(-1);
    check(e.finished >= e.admitted + e.modeledServiceMs, "unpadded response");
    check(e.queuedBodyBytes === expected.length, 'wire length');
    for (const key of ['accept-ranges','content-length','content-range','etag','location','age']) {
      check(res.headers[key] === expectedHeaders[key], 'header ' + key);
    }
  };

  for (const [k,response] of origin) await run(JSON.parse(k), response);
  const miss = rep({range:'bytes=101-102'});
  await rejects(() => replay.lookup(miss,replay.idFor(miss)), 'Missing');
  check(originCalls === origin.size, 'replay fetched');
  return {assertions, lockWheels:urls.length, originCalls,
    replayFetches:originCalls-origin.size, servedStatuses:replay.events.map(e=>e.status)};
}
module.exports = test;
if (require.main === module) {
  const {join} = require('node:path');
  test({
    server:require('node:fs').readFileSync(join(__dirname,'server.cjs'),'utf8'),
    model:require('./model.cjs'), torch:require('./torch.cjs'), urls:require('./lock-wheels.json'),
    createHash:require('node:crypto').createHash, AbortController
  }).then(console.log).catch(e => { console.error(e); process.exitCode = 1; });
}
