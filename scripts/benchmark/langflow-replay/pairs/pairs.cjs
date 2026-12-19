'use strict';
// Positive percentages mean the second arm took longer.
function sorted(xs) { return xs.slice().sort((a,b) => a-b); }
function median(xs) {
  if (!xs.length) throw Error('empty sample');
  const s = sorted(xs), i = s.length >> 1;
  return s.length % 2 ? s[i] : (s[i-1]+s[i])/2;
}
function medianInterval(xs) {
  // Largest k such that P(Binomial(n, 1/2) < k) <= 1/40.
  const s = sorted(xs), n = BigInt(xs.length);
  let choose = 1n, tail = 0n, bounds = null;
  for (let j = 0n; 2n*j < n; j++) {
    tail += choose;
    if (40n*tail > 2n**n) break;
    bounds = [s[Number(j)], s[Number(n-1n-j)]];
    choose = choose*(n-j)/(j+1n);
  }
  return bounds;
}
function summarize(pairs) {
  if (!pairs.length || pairs.length % 2) throw Error('incomplete block');
  for (const {a,b} of pairs) for (const {ms} of [a,b]) {
    if (!(Number.isFinite(ms) && ms > 0)) throw Error('invalid timing');
  }
  const deltas = pairs.map(({a,b}) => 100*(b.ms/a.ms-1));
  const blocks = [];
  for (let i = 0; i < pairs.length; i += 2) {
    if (pairs[i].order + pairs[i+1].order !== 'ABBA' &&
        pairs[i].order + pairs[i+1].order !== 'BAAB') throw Error('unbalanced order');
    const logRatio = [pairs[i],pairs[i+1]]
      .reduce((sum,{a,b}) => sum + Math.log(b.ms/a.ms),0) / 2;
    blocks.push(100*Math.expm1(logRatio));
  }
  return {
    pairs:pairs.length, blocks:blocks.length,
    medianAMs:median(pairs.map(p => p.a.ms)), medianBMs:median(pairs.map(p => p.b.ms)),
    medianPairedPercent:median(deltas), medianBlockPercent:median(blocks),
    blockMedian95:medianInterval(blocks),
    medianAbsolutePairedPercent:median(deltas.map(d => Math.abs(d))),
    pairedPercentRange:[Math.min(...deltas),Math.max(...deltas)],
    byOrder:Object.fromEntries(['AB','BA'].map(order =>
      [order,median(deltas.filter((_,i) => pairs[i].order === order))])),
    differingLockPairs:pairs.filter(p => p.a.lock !== p.b.lock).length
  };
}
function seconds(s) {
  const n = Number(s);
  if (!/^\d+$/.test(s) || n > 0xffffffff) throw Error('unsupported cache lifetime');
  return n;
}
function remainingMs(h) {
  // Restricted to simple directives. Fail closed on ambiguous syntax.
  const cc = h['cache-control'] ?? '';
  if (cc && !cc.split(',').every(s => /^[ \t]*[a-z0-9-]+(?:=[a-z0-9-]+)?[ \t]*$/i.test(s))) {
    throw Error('unsupported cache directive');
  }
  const ages = cc.split(',').map(s => s.trim()).filter(s => /^max-age\b/i.test(s));
  if (ages.length > 1) throw Error('ambiguous max-age');
  let ms = 0;
  if (ages.length) {
    ms = 1000*seconds(ages[0].match(/^max-age\s*=\s*(\d+)$/i)?.[1]);
  } else if (h.expires) {
    const end = Date.parse(h.expires), start = Date.parse(h.date);
    if (new Date(end).toUTCString() !== h.expires ||
        new Date(start).toUTCString() !== h.date) throw Error('unsupported Date/Expires');
    ms = Math.max(0,end-start);
  } else if (h['last-modified']) {
    if (new Date(h['last-modified']).toUTCString() !== h['last-modified']) {
      throw Error('unsupported Last-Modified');
    }
    ms = 600000;
  }
  return ms - 1000*seconds(h.age ?? '0');
}
function expiryWindows(prime, entries) {
  const windows = [];
  for (const id of new Set(prime.ids)) {
    const ttl = remainingMs(entries.get(id).headers);
    // Nonpositive lifetime means stale on arrival.
    if (ttl > 0) windows.push({
      id, lo:prime.startWall - 2000 + ttl, hi:prime.endWall + 2000 + ttl
    });
  }
  return windows;
}

async function group(spec, io) {
  if (!['warm','cold'].includes(spec.cache) ||
      !Number.isInteger(spec.blocks) || spec.blocks < 1 || spec.blocks > 10000) {
    throw Error('invalid group');
  }
  const warm = spec.cache === 'warm';
  let windows = [], ids = [], primeEnd = null, first = null;
  const locks = {}, samples = {AA:[]};
  if (spec.candidate) samples.AB = [];
  function remember(binary, r) {
    if (!r.lock || !Number.isFinite(r.startWall) || !(r.endWall >= r.startWall)) {
      throw Error('missing lock or invalid clock');
    }
    if ((locks[binary] ??= r.lock) !== r.lock) throw Error('nondeterministic lock');
  }
  if (warm) {
    await io.restore(false);
    const prime = await io.trial('stock', {phase:'prime'});
    remember('stock',prime);
    windows = expiryWindows(prime,io.entries);
    ids = [...new Set(prime.ids)].sort();
    primeEnd = prime.endWall;
    await io.saveSeed();
  }
  for (let block = 0; block < spec.blocks; block++) {
    const groups = Object.keys(samples);
    if (block % 2) groups.reverse();
    for (const comparison of groups) {
      for (const order of spec.reverse ? ['BA','AB'] : ['AB','BA']) {
        const pair = {order};
        for (const arm of order) {
          const binary = arm === 'B' && comparison === 'AB' ? 'candidate' : 'stock';
          await io.restore(warm);
          const result = await io.trial(binary, {
            phase:'timed', cache:spec.cache, block, comparison, order, arm, primeEnd
          });
          remember(binary,result);
          first ??= result.startWall;
          const overlap = windows.find(w => w.lo <= result.endWall && w.hi >= first);
          if (overlap) throw Error('possible seed freshness transition for ' + overlap.id);
          pair[arm.toLowerCase()] = {ms:result.ms, lock:result.lock};
        }
        samples[comparison].push(pair);
      }
    }
  }
  const report = Object.fromEntries(Object.entries(samples).map(([k,v]) => [k,summarize(v)]));
  if (warm && io.recordPolicy) {
    const byId = new Map(windows.map(w => [w.id,w]));
    await io.recordPolicy(ids.map(id => [id,byId.get(id)?.lo > first ? 'fresh' : 'stale']));
  }
  return report;
}
module.exports = {median, medianInterval, summarize, remainingMs, expiryWindows, group};
