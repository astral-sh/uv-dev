'use strict';
const {group, medianInterval, summarize, remainingMs, expiryWindows} = require('./pairs.cjs');
let checks = 0;
function ok(condition,reason) { checks++; if (!condition) throw Error(reason); }
function near(x,y) { ok(Math.abs(x-y)<1e-9,x+' != '+y); }
async function rejects(run,reason) {
  try { await run(); } catch (err) {
    ok(err.message.includes(reason),String(err));
    return;
  }
  throw Error('did not catch '+reason);
}
function fake(spec, fault) {
  let restored, seeded = false, timed = 0, time = 0, primed = false;
  const arms = {AA:'',AB:''};
  const io = {
    entries:new Map([['e',{headers:{'cache-control':'max-age=600'}}]]),
    restore(warm) {
      ok(restored === undefined,'unused restore');
      ok(!warm || seeded, 'used seed too early');
      restored = warm;
    },
    recordPolicy(rows) {
      ok(spec.cache === 'warm' && JSON.stringify(rows) === '[["e","fresh"]]','wrong TTL report');
    },
    saveSeed() {
      ok(primed && !timed && !seeded,'wrong seed point');
      seeded = true;
    },
    trial(binary,{arm,comparison,phase}) {
      time += 300;
      const r = {ms:binary === 'stock' ? 200 : 180, startWall:time, endWall:time+200,
                 lock:binary,ids:['e']};
      if (phase === 'prime') {
        ok(spec.cache === 'warm' && restored === false && binary === 'stock','prime setup');
        primed = true;
      } else {
        timed++;
        ok(restored === (spec.cache === 'warm'),'wrong cache');
        ok(binary === (arm === 'B' && comparison === 'AB' ? 'candidate' : 'stock'),'wrong arm');
        arms[comparison] += arm;
        fault?.(r,timed);
      }
      restored = undefined;
      return r;
    }
  };
  return {io,arms};
}


// A failed mount/unmount must never trigger recursive removal of a lower or live view.
function lifecycle(failAt) {
  const paths = new Set(['blank','base']), mounted = new Set(), fault = Error('fault');
  let call = 0;
  const step = () => { if (++call === failAt) throw fault; };
  const fs = {
    mkdirSync(p) { step(); ok(!paths.has(p),'duplicate mkdir'); paths.add(p); },
    renameSync(p,d) {
      step();
      ok(p === 'cache.upper' && d === 'seed' && !mounted.has('cache'),'bad seal');
      ok(paths.delete(p) && !paths.has(d),'bad rename');
      paths.add(d);
    },
    rmdirSync(p) {
      step();
      ok(!mounted.has(p) && paths.delete(p),'bad rmdir');
    },
    rmSync(p) {
      step();
      ok(/\.(upper|work)$/.test(p) && !mounted.has(p.split('.')[0]) &&
         paths.delete(p),'unsafe recursive removal');
    }
  };
  function command(file,args) {
    step();
    const p = args.at(-1);
    if (file === '/bin/mount') {
      const base = args[4].split(',')[0].split('=')[1];
      ok(paths.has(base) && !mounted.has(p),'invalid mount');
      mounted.add(p);
    } else ok(file === '/bin/umount' && mounted.delete(p),'invalid unmount');
  }
  const {overlay,seal,release} = require('./layers.cjs')(fs,command);
  try {
    overlay('base','workspace');
    overlay('blank','cache');
    seal('cache','seed');
    release();
    overlay('base','workspace');
    overlay('seed','cache');
    release();
    ok(paths.has('seed'),'lost seed');
  } catch (err) { if (err !== fault) throw err; }
  release();
  ok(mounted.size === 0 && paths.has('blank') && paths.has('base'),'lost lower or leaked mount');
}

async function test() {
  for (let point = 0; point <= 40; point++) lifecycle(point);
  for (const cache of ['cold','warm']) for (const candidate of ['candidate',null]) {
    for (const reverse of [false,true]) {
      const spec = {cache,candidate,reverse,blocks:8};
      const {io,arms} = fake(spec), report = await group(spec,io);
      ok(Object.keys(report).length === (candidate ? 2 : 1), 'missing comparison');
      for (const [k,row] of Object.entries(report)) {
        const delta = k === 'AA' ? 0 : -10;
        near(row.medianAMs,200);
        near(row.medianBMs,k === 'AA' ? 200 : 180);
        near(row.medianPairedPercent,delta);
        near(row.medianBlockPercent,delta);
        near(row.medianAbsolutePairedPercent,Math.abs(delta));
        for (const d of [...Object.values(row.byOrder),...row.pairedPercentRange]) near(d,delta);
        near(row.blockMedian95[0],delta);
        near(row.blockMedian95[1],delta);
        near(row.pairs,16);
        near(row.differingLockPairs,k === 'AA' ? 0 : 16);
        ok(arms[k] === (reverse ? 'BAAB' : 'ABBA').repeat(spec.blocks),'arm schedule');
      }
    }
  }
  const spec = {cache:'warm', candidate:'candidate', blocks:1};
  for (let stop = 1; stop <= 8; stop++) {
    const {io} = fake(spec,(_,i) => { if (i === stop) throw Error('miss'); });
    await rejects(() => group(spec,io),'miss');
  }
  for (const [key,value,reason] of [
    ['lock','changed','nondeterministic'],['endWall',NaN,'clock'],
    ['endWall',610000,'freshness transition'],['ms',0,'invalid timing']
  ]) {
    const {io} = fake(spec,(r,i) => { if (i === 8) r[key] = value; });
    await rejects(() => group(spec,io),reason);
  }
  // ABBA cancels log-linear drift.
  const t = ms => ({ms});
  near(summarize([
    {a:t(100), b:t(90*1.1), order:'AB'},
    {b:t(90*1.1**2), a:t(100*1.1**3), order:'BA'}
  ]).medianBlockPercent,-10);
  // Count sign patterns that would place both confidence limits to one side of the median.
  for (let n = 1; n <= 16; n++) {
    const interval = medianInterval(Array.from({length:n},(_,i) => i));
    if (!interval) {
      ok(n <= 5,'finite interval exists');
      continue;
    }
    const [lo,hi] = interval;
    let miss = 0, narrower = 0;
    for (let mask = 0; mask < 2**n; mask++) {
      let negatives = 0;
      for (let m = mask; m; m &= m-1) negatives++;
      if (negatives <= lo || negatives > hi) miss++;
      if (negatives <= lo+1 || negatives >= hi) narrower++;
    }
    ok(miss*20 <= 2**n && narrower*20 > 2**n,'incorrect 95% bounds');
  }
  const date = 'Mon, 01 Jan 2024 00:00:00 GMT';
  near(remainingMs({age:'200','cache-control':'public, MAX-AGE=600, immutable'}),400000);
  near(remainingMs({date,expires:new Date(Date.parse(date)+30000).toUTCString()}),30000);
  near(remainingMs({'last-modified':date}),600000);
  for (const cc of ['max-age=30,max-age=40','max-age=NaN','max-age=-1']) {
    await rejects(() => remainingMs({'cache-control':cc}),'');
  }
  for (let req = 0; req <= 5900; req += 137) {
    for (let flush = req; flush <= 5900; flush += 433) {
      for (let age = 0; age <= 17; age++) {
        const entry = {headers:{'cache-control':'max-age=15',age:String(age)}};
        const [window] = expiryWindows(
          {startWall:0,endWall:5900,ids:['e']},new Map([['e',entry]]));
        const expiry = (Math.min(Math.floor(req/1000)-age,Math.floor(flush/1000))+15)*1000;
        ok(window ? expiry >= window.lo && expiry <= window.hi : expiry <= req,
           'expiry escaped bounds');
      }
    }
  }
  const {verifyRelease,gitEnv,primedIds} = require('./transport.cjs');
  const names = ['model.cjs','server.cjs','cert.sh','smoke.cjs'];
  const digest = 'a'.repeat(64), fakeSpec = {simSha256Sums:digest};
  for (const [extra,git,failure] of [
    [[],false,null],[[],true,'incomplete'],[['dify-git.cjs'],true,null],
    [['smoke.cjs'],false,'bad replay'],[['../bad'],false,'bad replay']
  ]) {
    const verify = () => verifyRelease({...fakeSpec,difyGit:git},
      () => names.concat(extra).map(f => digest+'  '+f).join('\n'),() => digest);
    if (failure) await rejects(verify,failure);
    else ok(verify() === digest,'wrong release');
  }
  await rejects(() => verifyRelease(fakeSpec,()=>'',
    () => 'b'.repeat(64)),'mismatch');
  await rejects(() => verifyRelease(fakeSpec,() => names.map(f => digest+'  '+f).join('\n'),
    f => f === 'model.cjs' ? 'b'.repeat(64) : digest),'bad replay file');
  ok(Object.keys(gitEnv({},'/ca')).length === 0,'Git enabled without opt-in');
  const env = gitEnv({difyGit:true},'/ca');
  ok(env.GIT_CONFIG_COUNT === '2' && env.GIT_CONFIG_KEY_0 === 'protocol.version' &&
     env.GIT_CONFIG_VALUE_0 === '2' && env.GIT_CONFIG_KEY_1 === 'transfer.advertiseSID' &&
     env.GIT_CONFIG_VALUE_1 === 'false' && env.GIT_SSL_CAINFO === '/ca' &&
     env.GIT_ALLOW_PROTOCOL === 'file:https','wrong Git env');
  await rejects(() => gitEnv({difyGit:true,mirror:'dir'},'/ca'),'local Git');
  const hosts = ['pypi.org','files.pythonhosted.org','api.github.com','raw.githubusercontent.com',
                 'github.com','unsupported'];
  const events = hosts.map((_,id) => ({id,queuedBodyBytes:10}));
  const entries = new Map(hosts.map((host,id) => [id,{rep:[host]}]));
  ok(String(primedIds(events.slice(0,5),entries,true)) === '0,1,2,3','wrong Dify policy');
  ok(String(primedIds(events.slice(0,2),entries,false)) === '0,1','wrong PyPI policy');
  for (const [n,git] of [[3,false],[6,false],[6,true]]) {
    await rejects(() => primedIds(events.slice(0,n),entries,git),'unexpected replay source');
  }
  for (const patch of [{uploadBytes:-1},{queuedBodyBytes:NaN},{error:'fail'}]) {
    await rejects(() => primedIds([{...events[0],...patch}],entries,true),'bad replay event');
  }
  for (const host of ['download.pytorch.org','download-r2.pytorch.org']) {
    const events = [{id:1,queuedBodyBytes:4}], entries = new Map([[1,{rep:[host]}]]);
    await rejects(() => primedIds(events,entries,false,false),'unexpected replay source');
    ok(primedIds(events,entries,false,true)[0] === 1,'missing from prime signature');
  }
  const verifyCPU = files => verifyRelease({...fakeSpec,langflowCPU:true},
    () => files.map(f => digest+'  '+f).join('\n'), () => digest);
  await rejects(() => verifyCPU(names), 'incomplete');
  ok(verifyCPU([...names,'torch.cjs']) === digest, 'CPU release');
  return checks;
}
module.exports = test;
if (require.main === module) test().then(n => console.log(n+' checks passed'));
