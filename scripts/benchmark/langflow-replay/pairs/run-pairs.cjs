'use strict';
// Linux adapter for one workload and cache state.
const fs = require('node:fs');
const {spawn, execFileSync} = require('node:child_process');
const {once} = require('node:events');
const {createHash} = require('node:crypto');
const {setTimeout:sleep} = require('node:timers/promises');
const {join, relative, isAbsolute, dirname, resolve} = require('node:path');
const {group} = require('./pairs.cjs');
const {verifyRelease,gitEnv,primedIds} = require('./transport.cjs');

function check(ok, reason) { if (!ok) throw Error(reason); }
function inside(root, p) {
  const rel = relative(root,p);
  return !isAbsolute(rel) && rel !== '..' && !rel.startsWith('../');
}
function assertLoopbackOnly() {
  const devices = fs.readFileSync('/proc/net/dev','utf8').trim().split('\n').slice(2);
  check(devices.length === 1 && devices[0].trim().startsWith('lo:'), 'need isolated loopback');
}
function hashFile(p) {
  const fd = fs.openSync(p,'r'), h = createHash('sha256'), b = Buffer.allocUnsafe(1<<20);
  try {
    let n;
    while ((n = fs.readSync(fd,b,0,b.length,null)) > 0) h.update(b.subarray(0,n));
    return h.digest('hex');
  } finally { fs.closeSync(fd); }
}
function tree(root, checkProject = false) {
  const h = createHash('sha256');
  function visit(p) {
    const s = fs.lstatSync(p,{bigint:true}), r = relative(root,p);
    const row = [r,String(s.mode),String(s.mtimeNs)];
    if (s.isFile()) row.push(hashFile(p));
    else if (s.isSymbolicLink()) {
      const link = fs.readlinkSync(p);
      if (checkProject) check(!isAbsolute(link) && inside(root,fs.realpathSync(p)), 'external link '+p);
      row.push(link);
    } else check(s.isDirectory(), 'unexpected file type '+p);
    h.update(JSON.stringify(row)+'\n');
    if (s.isDirectory()) for (const name of fs.readdirSync(p).sort()) visit(join(p,name));
  }
  visit(root);
  return h.digest('hex');
}
function copy(src,dst) {
  execFileSync('/bin/cp',['-a','--reflink=auto','--',src,dst]);
}

// Linux overlayfs preserves the lower files' ctime. Mount over the parent so
// even the project and cache roots come from the lower layer.
function stamp(root) {
  const h = createHash('sha256');
  function visit(path) {
    const s = fs.lstatSync(path,{bigint:true});
    const item = [relative(root,path),s.mode,s.ctimeNs,s.mtimeNs];
    if (s.isDirectory()) item.push(s.ino,s.birthtimeNs);
    h.update(JSON.stringify(item.map(String))+'\n');
    if (s.isDirectory()) for (const name of fs.readdirSync(path).sort()) visit(join(path,name));
  }
  visit(root);
  return h.digest('hex');
}
const {overlay,seal,release} = require('./layers.cjs')(fs,execFileSync);

const live = new Set();
function killGroup(pid) {
  try { process.kill(-pid,'SIGKILL'); return true; }
  catch (err) { if (err.code !== 'ESRCH') throw err; return false; }
}
process.on('exit', () => { for (const pid of live) killGroup(pid); });
for (const sig of ['SIGINT','SIGTERM','SIGHUP']) process.on(sig, () => process.exit(1));

// Capture to regular files. The interval includes spawn and notification of child exit.
function launch(command,args,cwd,env,out,timeoutMs) {
  const a = fs.openSync(out+'.stdout','wx'), b = fs.openSync(out+'.stderr','wx');
  const options = {cwd, env, detached:true, stdio:['ignore',a,b]};
  const startWall = Date.now(), t0 = process.hrtime.bigint();
  const child = spawn(command,args,options);
  fs.closeSync(a);
  fs.closeSync(b);
  if (child.pid) live.add(child.pid);
  let timeout = false;
  const timer = setTimeout(() => {
    timeout = true;
    if (child.pid) killGroup(child.pid);
  },timeoutMs);
  const done = once(child,'exit').then(([code,signal]) => {
    const ms = Number(process.hrtime.bigint()-t0)/1e6, endWall = Date.now();
    const stragglers = killGroup(child.pid);
    live.delete(child.pid);
    return {ms,startWall,endWall,code,signal,timeout,stragglers};
  }, err => ({error:String(err)})).finally(() => clearTimeout(timer));
  return {child,done};
}
function jsonLines(p) {
  const lines = fs.readFileSync(p,'utf8').split('\n');
  check(lines.pop() === '', 'truncated log '+p);
  return lines.map(l => JSON.parse(l));
}
async function ready(p,processHandle) {
  let exited = false;
  processHandle.done.then(() => exited = true);
  while (!exited) {
    const text = fs.readFileSync(p,'utf8');
    if (text.includes('\n')) return JSON.parse(text.split('\n')[0]);
    await sleep(10);
  }
  throw Error('replay exited before ready. See '+p);
}
function succeeded(r) {
  return r.code === 0 && !r.timeout && !r.stragglers && !r.error;
}

async function main() {
  const epoch = Date.now(), anchor = process.hrtime.bigint();
  function checkClock() {
    check(Math.abs(Date.now()-epoch-Number(process.hrtime.bigint()-anchor)/1e6) < 500,
          'wall clock drift');
  }
  assertLoopbackOnly();
  const spec = JSON.parse(fs.readFileSync(process.argv[2],'utf8'));
  for (const key of ['source','stock','python','simDir','fixture','tls','outputParent',
                     ...['candidate','gitConfig','mirror'].filter(k => spec[k])]) {
    check(isAbsolute(spec[key]), 'need absolute path for '+key);
    spec[key] = fs.realpathSync(spec[key]);
  }
  check(!inside(spec.source,spec.outputParent), 'output directory in source tree');
  check(Number.isInteger(spec.timeoutMs) && spec.timeoutMs > 0 && spec.timeoutMs <= 86400000,
        'timeoutMs outside (0, 1 day]');
  const delay = spec.warmSeedWaitMs ?? 0;
  check(Number.isInteger(delay) && delay >= 0 && delay <= 86400000,'invalid seed wait');
  check(spec.path && spec.path.split(':').every(p => isAbsolute(p)), 'need absolute PATH');
  check(/^\d\d\d\d-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(spec.cutoff), 'need fixed UTC cutoff');
  const root = fs.mkdtempSync(join(spec.outputParent,'uv-pairs-'));
  console.log(root);
  check(/^[-/._a-zA-Z0-9]+$/.test(root),'unsupported path for overlay mount');
  const shared = fs.readFileSync('/proc/self/mountinfo','utf8').split('\n')
    .some(s => s.split(' - ')[0].includes(' shared:'));
  check(!shared,'use a private mount namespace');
  const projectBase = join(root,'project-base'), empty = join(root,'empty');
  const work = join(root,'workspace'), cacheView = join(root,'uv'), seedView = join(root,'seed');
  const source = join(work,'project'), cache = join(cacheView,'cache'), seed = join(seedView,'cache');
  const home = join(root,'home'), tmp = join(root,'tmp');
  const cwd = resolve(source,spec.project ?? '.');
  check(inside(source,cwd), 'bad project path');
  const lockPath = join(cwd,'uv.lock'), manifest = join(spec.fixture,'manifest.json');
  const sourceLock = join(spec.source,relative(source,lockPath));
  check(hashFile(manifest) === spec.snapshotSha, 'fixture changed');
  const server = join(spec.simDir,'server.cjs');
  const verifyReplay = () => verifyRelease(spec,
    () => fs.readFileSync(join(spec.simDir,'SHA256SUMS'),'utf8'),
    f => hashFile(join(spec.simDir,f)));
  verifyReplay();

  // Prevent discovery of a containing workspace or resolver configuration.
  for (let p = root;; p = dirname(p)) {
    for (const file of ['pyproject.toml','uv.toml','.git']) {
      check(!fs.existsSync(join(p,file)), 'ancestor config '+join(p,file));
    }
    if (p === dirname(p)) break;
  }
  const env = {
    PATH:spec.path, LANG:'C.UTF-8', TZ:'UTC',
    HOME:home, TMPDIR:tmp, XDG_CONFIG_DIRS:join(home,'no-system-config'),
    UV_PYTHON_DOWNLOADS:'never', UV_DEFAULT_INDEX:'https://pypi.org/simple',
    UV_CACHE_DIR:cache, UV_NO_PROGRESS:'1', SSL_CERT_FILE:join(spec.tls,'ca.pem'),
    GIT_CONFIG_NOSYSTEM:'1', GIT_CONFIG_GLOBAL:spec.gitConfig ?? '/dev/null',
    GIT_TERMINAL_PROMPT:'0', GIT_ALLOW_PROTOCOL:'file',
    RAYON_NUM_THREADS:'4', UV_CONCURRENT_DOWNLOADS:'16',
    UV_CONCURRENT_BUILDS:'4', UV_CONCURRENT_INSTALLS:'4',
    ...gitEnv(spec,join(spec.tls,'ca.pem'))
  };
  fs.mkdirSync(home);
  fs.mkdirSync(tmp);
  const args = ['lock','--python',spec.python,'--exclude-newer',spec.cutoff];
  if (spec.mode === 'full') args.push('--upgrade');
  else if (spec.mode === 'targeted') {
    check(/^[a-z0-9]+(-[a-z0-9]+)*$/.test(spec.package ?? ''), 'expected normalized package');
    args.push('--upgrade-package',spec.package);
  } else check(spec.mode === 'fresh','unknown mode');

  function gitFingerprint() {
    const git = env.PATH.split(':').map(p => join(p,'git')).find(p => fs.existsSync(p));
    check(git,'no git in benchmark PATH');
    const info = args => execFileSync(git,args,{env,encoding:'utf8'}).trim();
    return {git,version:info(['--version','--build-options']),sha256:hashFile(git),
            transportSha:hashFile(join(info(['--exec-path']),'git-remote-https'))};
  }
  function fingerprints() {
    return {source:tree(spec.source,true),
            initialLock:fs.existsSync(sourceLock) ? hashFile(sourceLock) : null,
            manifest:hashFile(manifest), replay:verifyReplay(),
            git:spec.difyGit ? gitFingerprint() : null,
            python:hashFile(spec.python), stock:hashFile(spec.stock),
            candidate:spec.candidate ? hashFile(spec.candidate) : null,
            gitConfig:spec.gitConfig ? hashFile(spec.gitConfig) : null,
            mirror:spec.mirror ? tree(spec.mirror,true) : null};
  }
  const write = (file,value) => fs.writeFileSync(join(root,file), JSON.stringify(value,null,2)+'\n',
                                                {flag:'wx'});
  const input = fingerprints();
  check(spec.mode === 'fresh' || input.initialLock, 'missing real initial lock');
  write('inputs.json', {
    spec, env, args, fingerprints:input, node:process.version, nodeSha:hashFile(process.execPath),
    runnerSha:hashFile(__filename), coreSha:hashFile(join(__dirname,'pairs.cjs')),
    layersSha:hashFile(join(__dirname,'layers.cjs')),
    transportSha:hashFile(join(__dirname,'transport.cjs')),
    host: Object.fromEntries(['/proc/cpuinfo','/proc/version','/proc/self/status']
      .map(f => [f,fs.readFileSync(f,'utf8')])),
    versions:Object.fromEntries(['stock','candidate','python'].filter(k => spec[k])
      .map(k => [k,execFileSync(spec[k],['--version'],{env,encoding:'utf8'}).trim()]))
  });
  fs.mkdirSync(join(root,'locks'));
  fs.mkdirSync(projectBase);
  const baseSource = join(projectBase,'project');
  copy(spec.source,baseSource);
  check(tree(baseSource,true) === input.source,'incomplete project copy');
  if (spec.mode === 'fresh') {
    fs.rmSync(join(baseSource,relative(source,lockPath)),{force:true});
  }
  const baseStamp = stamp(baseSource);
  fs.mkdirSync(join(empty,'cache'),{recursive:true});
  const emptyStamp = stamp(join(empty,'cache'));
  write('bases.json',{projectStamp:baseStamp,emptyStamp});
  const blank = join(root,'blank');
  fs.mkdirSync(blank);
  let serial = 0, seedSum, seedStamp, mountedProject, mountedEmpty;
  let costs;
  const io = {
    entries:new Map(JSON.parse(fs.readFileSync(manifest,'utf8')).map(e => [e.id,e])),
    recordPolicy(rows) {
      const sha256 = createHash('sha256').update(JSON.stringify(rows)).digest('hex');
      write('freshness.json',{sha256,rows});
    },
    async saveSeed() {
      seedSum = tree(cache);
      seedStamp = stamp(cache);
      seal(cacheView,seedView);
      check(tree(seed) === seedSum,'incomplete seed');
      write('seed.json',{sha256:seedSum,stamp:seedStamp});
      await sleep(delay);
    },
    restore(warm) {
      release();
      for (const dir of [home,tmp]) {
        fs.rmSync(dir,{recursive:true,force:true});
        fs.mkdirSync(dir);
      }
      overlay(projectBase,work);
      check(inside(source,fs.realpathSync(cwd)),'project escapes source');
      const projectStamp = stamp(source);
      check(projectStamp === (mountedProject ??= projectStamp),'project inode or timestamp changed');
      if (spec.mode !== 'fresh') {
        check(hashFile(lockPath) === input.initialLock,'lock restore failed');
      }
      if (spec.cache === 'warm' && !warm) {
        // Every entry is created in the upper. Seal it without copying.
        overlay(blank,cacheView);
        fs.mkdirSync(cache);
      } else {
        overlay(warm ? seedView : empty,cacheView);
        const cacheStamp = stamp(cache);
        check(cacheStamp === (warm ? seedStamp : (mountedEmpty ??= cacheStamp)),
              'cache inode or timestamp changed');
      }
    },
    async trial(binary, tags) {
      assertLoopbackOnly();
      checkClock();
      const name = String(serial++).padStart(5,'0'), dir = join(root,name);
      fs.mkdirSync(dir);
      const replay = join(dir,'proxy'), uv = join(dir,'uv');
      write(join(name,'trial.json'), {binary,...tags});
      const proxy = launch(process.execPath, [
        server,'replay',spec.fixture,'0',join(spec.tls,'cert'),join(spec.tls,'key')
      ],root, {SNAPSHOT_SHA:spec.snapshotSha},replay, spec.timeoutMs + 600000);
      let run, proxyRun, url;
      try {
        const info = await ready(replay+'.stdout',proxy);
        check(info.ready === 'replay' && info.sha256 === spec.snapshotSha &&
              Number.isInteger(info.port) && info.port > 0, 'wrong server');
        const model = JSON.stringify(info.model);
        check(model && (costs ??= model) === model,'network model missing or changed');
        url = 'http://127.0.0.1:'+info.port;
        run = await launch(spec[binary], args, cwd, {
          ...env, HTTPS_PROXY:url, HTTP_PROXY:url, https_proxy:url, http_proxy:url
        },uv,spec.timeoutMs).done;
      } finally {
        proxy.child.kill('SIGTERM');
        proxyRun = await proxy.done;
        write(join(name,'exit.json'), {run,proxyRun,url});
      }
      checkClock();
      check(succeeded(proxyRun),'infrastructure failure. See '+replay);
      const [,summary,...events] = jsonLines(replay+'.stdout');
      check(summary?.summary?.invalid?.length === 0 &&
            summary.summary.requests === events.length, 'invalid replay');
      if (!succeeded(run)) {
        const kind = run.timeout ? 'timeout' :
          run.error || run.stragglers || run.signal ? 'process failure' :
          fs.readFileSync(uv+'.stderr','utf8').includes('No solution found') ?
            'unsatisfiable (verify stderr)' : 'uv failure';
        throw Error(kind+'. See '+uv+'.stderr');
      }
      const lock = hashFile(lockPath), saved = join(root,'locks',lock);
      if (!fs.existsSync(saved)) fs.copyFileSync(lockPath,saved);
      const ids = primedIds(events,io.entries,spec.difyGit,spec.langflowCPU);
      if (spec.langflowCPU && tags.phase === 'prime') {
        check(ids.every(id => io.entries.get(id).status !== 304),
              'cannot infer seed freshness from a merged 304');
      }
      const r = {
        ...run,lock,requests:events.length,
        uploadBytes:events.reduce((n,e) => n + (e.uploadBytes ?? 0),0),
        bytesQueued:events.reduce((n,e) => n + e.queuedBodyBytes,0),
        cancelled:events.filter(e => e.cancelled).length,
        ids:tags.phase === 'prime' ? ids : undefined
      };
      write(join(name,'result.json'), r);
      return r;
    }
  };
  try {
    let result;
    try { result = await group(spec,io); }
    finally { release(); }
    check(stamp(baseSource) === baseStamp,'project base changed');
    check(JSON.stringify(fingerprints()) === JSON.stringify(input), 'inputs changed');
    if (seedSum) check(tree(seed) === seedSum,'seed changed');
    check(stamp(join(empty,'cache')) === emptyStamp,'cold lower changed');
    write('network.json',JSON.parse(costs));
    write('mounted.json',{projectStamp:mountedProject,coldStamp:mountedEmpty});
    write('summary.json',result);
  } catch (err) {
    write('invalid.json',{error:String(err)});
    throw err;
  }
}
main().catch(err => { console.error(err); process.exit(1); });
