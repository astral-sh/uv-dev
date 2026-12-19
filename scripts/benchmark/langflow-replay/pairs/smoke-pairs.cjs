'use strict';
// Usage: node smoke-pairs.cjs /absolute/path/to/replay-v2
const fs = require('node:fs');
const {execFileSync,spawnSync} = require('node:child_process');
const {join} = require('node:path');
const {createHash} = require('node:crypto');
const assert = require('node:assert/strict');

const simDir = fs.realpathSync(process.argv[2]), root = fs.mkdtempSync('/tmp/uv-pairs-test-');
console.log('Smoke-test files: '+root);
const mkdir = (...xs) => {
  const p = join(root,...xs); fs.mkdirSync(p,{recursive:true}); return p;
};
const tls = join(root,'tls'), fixture = mkdir('fixture'), source = mkdir('input');
execFileSync('/bin/sh',[join(simDir,'cert.sh'),tls]);
const sha = x => createHash('sha256').update(x).digest('hex');
const rep = ['pypi.org','/simple/test/','*/*','identity'], body = 'test';
const range = ['download-r2.pytorch.org',
  '/whl/cpu/torch-1.0%2Bcpu-py3-none-any.whl', 'GET',
  {accept:'*/*','accept-encoding':'identity',range:'bytes=-4','user-agent':'pairs'}];
const manifest = JSON.stringify([{
  schema:2,id:sha(JSON.stringify(rep)),rep,status:200,size:body.length,blob:sha(body),
  headers:{'cache-control':'max-age=600'}
},{
  schema:2,id:sha(JSON.stringify(range)),rep:range,status:206,size:body.length,blob:sha(body),
  headers:{etag:'"frozen"','content-range':'bytes 36-39/40','content-length':'4',
    'cache-control':'max-age=600'}
}]);
fs.writeFileSync(join(mkdir('fixture','blobs'),sha(body)),body);
fs.writeFileSync(join(fixture,'manifest.json'),manifest);
fs.writeFileSync(join(source,'uv.lock'),'initial');
fs.writeFileSync(join(source,'pyproject.toml'),'[project]\nname="test"\nversion="1"\n');

const program = [
  '#!/bin/sh','set -eu','if [ "$1" = --version ]; then echo stub; exit; fi',
  'if [ -f "$UV_CACHE_DIR/cache" ]; then',
  '  test "$(cat "$UV_CACHE_DIR/project-time")" = "$(stat -c %z pyproject.toml)"',
  '  test "$(cat "$UV_CACHE_DIR/file-time")" = "$(stat -c %z "$UV_CACHE_DIR/cache")"',
  '  test "$(cat "$UV_CACHE_DIR/cache")" = seed; echo warm; echo modified > "$UV_CACHE_DIR/cache"',
  'else echo cold; echo seed > "$UV_CACHE_DIR/cache"; fi',
  'stat -c %z pyproject.toml > "$UV_CACHE_DIR/project-time"',
  'stat -c %z "$UV_CACHE_DIR/cache" > "$UV_CACHE_DIR/file-time"',
  'if [ -f uv.lock ]; then test "$(cat uv.lock)" = initial; echo existing;',
  'else echo fresh; fi',
  'test ! -e "$HOME/dirty" && test ! -e dirty',
  'touch "$HOME/dirty" dirty',
  'body=$(curl -q --fail --silent --show-error --cacert "$SSL_CERT_FILE" '+
    '-H "Accept-Encoding: identity" https://pypi.org/simple/test/)',
  'test "$body" = test',
  'part=$(curl -q --fail --silent --show-error --cacert "$SSL_CERT_FILE" -w "%{http_code}" '+
    '-A pairs -r -4 -H "Accept-Encoding: identity" https://'+range[0]+range[1]+')',
  'test "$part" = test206',
  'echo resolved > uv.lock',''
].join('\n');
function stub(name,script) {
  const path = join(root,name); fs.writeFileSync(path,script,{mode:0o755}); return path;
}
const stock = stub('stock',program);
function run(extra) {
  const spec = {
    langflowCPU:true,simDir,source,stock,candidate:stock,tls,fixture,outputParent:root,mode:'full',
    path:'/usr/local/bin:/usr/bin:/bin',python:'/bin/true',cutoff:'2026-06-24T00:00:00Z',
    cache:'cold',timeoutMs:30000,blocks:1,snapshotSha:sha(manifest),
    simSha256Sums:sha(fs.readFileSync(join(simDir,'SHA256SUMS'))),...extra
  };
  const input = join(root,'spec.json');
  fs.writeFileSync(input,JSON.stringify(spec));
  const r = spawnSync(process.execPath,[join(__dirname,'run-pairs.cjs'),input],
                      {encoding:'utf8'});
  if (r.error) throw r.error;
  const dir = r.stdout.trim();
  assert(dir.startsWith(root+'/uv-pairs-'),r.stderr);
  const read = file => fs.readFileSync(join(dir,file),'utf8');
  return {...r,dir,read,json:file => JSON.parse(read(file))};
}

for (const [cache,mode] of [['warm','full'],['cold','fresh']]) {
  const r = run({cache,mode});
  assert.equal(r.status,0,r.stderr);
  for (const row of Object.values(r.json('summary.json'))) {
    assert.equal(row.pairs,2); assert.equal(row.differingLockPairs,0);
  }
  const trials = fs.readdirSync(r.dir).filter(f => /^\d+$/.test(f));
  assert.equal(trials.length,cache === 'warm' ? 9 : 8);
  for (const n of trials) {
    const {phase} = r.json(n+'/trial.json'), expected = phase === 'prime' ? 'cold' : cache;
    assert.deepEqual(r.read(n+'/uv.stdout').trim().split('\n'),
                     [expected,mode === 'full' ? 'existing' : 'fresh']);
    assert.equal(r.json(n+'/result.json').requests,2);
  }
}
for (const [binary,timeoutMs,error] of [
  [stub('miss',program.replace('/simple/test/','/simple/miss/')),30000,'infrastructure failure'],
  [stub('slow',program+'sleep 30\n'),750,'timeout'],
  [stub('fail',program+'echo "No solution found" >&2; exit 1\n'),30000,'unsatisfiable']
]) {
  const r = run({stock:binary,candidate:null,timeoutMs});
  assert.notEqual(r.status,0);
  assert(!fs.existsSync(join(r.dir,'summary.json')));
  assert(r.json('invalid.json').error.includes(error),r.stderr);
}
console.log('Linux adapter checks passed. Stub timings have no performance meaning.');
