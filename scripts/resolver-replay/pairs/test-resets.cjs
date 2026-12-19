'use strict';
// Test only installations assembled from the two pinned releases below.
const known = ["b171a5cbf77d868bdcf2f882d5e4fe560dcf91a83b2b7b6c34cb3a3b426412c5","f207158f8ec39a4fad1b568d6a90dbf12a596349eb09f1c6f3f2c3233a5d95dd"];
async function test(sha,files,AbortController) {
  if (!known.includes(sha(files.SHA256SUMS))) throw Error('unknown release');
  for (const line of files.SHA256SUMS.trim().split('\n')) {
    const [expected,file] = line.split('  ');
    if (sha(files[file]) !== expected) throw Error('damaged source '+file);
  }
  const modules = {};
  for (const file of ['dify-git.cjs','model.cjs']) {
    if (!files[file]) continue;
    const m = {};
    new Function('require','module',files[file])(p => modules[p],m);
    modules['./'+file] = m.exports;
  }
  const model = modules['./model.cjs'];
  const server = files['server.cjs'];
  const handler = server.slice(server.indexOf('async function handle('),server.indexOf('async function serve('));
  const routes = [['pypi.org','/simple/a/','HEAD'],['files.pythonhosted.org','/a.whl','GET']];
  const git = modules['./dify-git.cjs'];
  if (git) routes.push(['github.com',git.REPO+'/info/refs?service=git-upload-pack','GET']);
  let checked = 0;
  for (const [host,url,method] of routes) for (const phase of ['already','queued','admitted']) {
    let resetHook, clock = 0;
    const invalid = [], events = [], pool = new model.Pool(1);
    const stream = {rstCode:phase === 'already' ? 8 : 0,
      once(event,fn) {
        if (event !== 'close') throw Error('wrong listener');
        resetHook = fn;
      }
    };
    function reset() { stream.rstCode = 8; resetHook?.(); }
    const bindings = { ...model, git, invalid, events, pool, AbortController,
      mode:'replay', now:() => clock, digest:sha, idFor:r => sha(JSON.stringify(r)),
      NGHTTP2_CANCEL:8, active:0, model:{latencyMs:20,bytesPerSecond:1000,chunk:4},
      lookup:() => ({status:200,headers:{},size:4}),
      sleep:async () => { clock += 20; if (phase === 'admitted') reset(); }
    };
    const handle = new Function(...Object.keys(bindings),handler+'\nreturn handle;')
      (...Object.values(bindings));
    const quiet = {on(){ return this; },destroy(){}};
    const request = {...quiet,headers:{host},url,stream,method,httpVersion:'2.0'};
    const response = {...quiet,writeHead(){ throw Error('sent after reset'); }};
    if (phase === 'queued') await pool.take(new AbortController().signal);
    const done = handle(request,response);
    if (phase === 'queued') {
      for (let i = 0; i < 20 && !pool.pending.size; i++) await Promise.resolve();
      if (pool.pending.size !== 1) throw Error('did not queue');
      reset();
      if (pool.pending.size !== 0) throw Error('reset remained queued');
      pool.release();
    }
    await done;
    const [e] = events;
    if (invalid.length || !e.cancelled || e.headers !== undefined || e.queuedBodyBytes ||
        (e.admitted !== undefined) !== (phase === 'admitted') ||
        pool.free !== 1 || pool.pending.size) throw Error(JSON.stringify({url,phase,e,invalid}));
    checked++;
  }
  return checked;
}
module.exports = test;
if (require.main === module) {
  const {join} = require('node:path'), {readFileSync} = require('node:fs');
  const {createHash} = require('node:crypto');
  const sha = s => createHash('sha256').update(s).digest('hex');
  const files = {SHA256SUMS:readFileSync(join(process.argv[2],'SHA256SUMS'),'utf8')};
  if (!known.includes(sha(files.SHA256SUMS))) throw Error('unknown release');
  for (const line of files.SHA256SUMS.trim().split('\n')) {
    const [,file] = line.split('  ');
    files[file] = readFileSync(join(process.argv[2],file),'utf8');
  }
  test(sha,files,AbortController).then(n => console.log(n+' cancellation cases passed'));
}
