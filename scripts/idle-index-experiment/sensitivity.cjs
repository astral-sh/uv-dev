'use strict';

const {graph, order, plan, schedule} = require('./planner.cjs');
const play = require('./play.cjs');

function checks() {
  let trials = 0;
  function visit(p) {
    if (p.length <= 7) {
      for (let i = 0; i < p.length; i++) visit([...p, i]);
      return;
    }
    const names = p.map((_, i) => String(i));
    const o = {names, p};
    const groups = plan(o, 7);
    let least = Infinity;
    const baseline = schedule(p, new Set(), false).t.at(-1);
    const transitive = names.filter((_, i) => p[i]);
    for (let mask = 0; mask < (1 << transitive.length); mask++) {
      const h = transitive.filter((_, i) => mask & (1 << i));
      for (const cold of [false, true]) {
        const end = schedule(p, new Set(h.map(Number)), cold).t.at(-1);
        const result = play(o, h, {width:Infinity, idleLimit:Infinity, metadata:() => +cold});
        if (result.t !== end || result.requests !== 7 * (1 + cold) || result.unused) {
          throw Error('playback disagrees with oracle');
        }
        if (!cold && end < baseline) least = Math.min(least, h.length);
        trials++;
      }
    }
    if (least !== (groups[0]?.length ?? Infinity)) throw Error('nonminimal first cut');
    const h = new Set();
    let last = baseline;
    for (const group of groups) {
      for (const x of group) {
        if (!p[+x] || h.has(+x)) throw Error('invalid hint');
        h.add(+x);
      }
      const end = schedule(p, h, false).t.at(-1);
      if (end >= last) throw Error('cut did not shorten schedule');
      last = end;
    }
  }
  visit([0]);
  return trials;
}

function hash(s) {
  let n = 2166136261;
  for (let i = 0; i < s.length; i++) n = Math.imul(n ^ s.charCodeAt(i), 16777619);
  n = Math.imul(n ^ n >>> 16, 0x7feb352d);
  n = Math.imul(n ^ n >>> 15, 0x846ca68b);
  return (n ^ n >>> 16) >>> 0;
}

const batches = [1, 1, 1, 1, 1, 5, 10, 4];
function versions(lock) {
  const result = new Map();
  for (const pkg of lock.split(/^\[\[(?:package|distribution)\]\]\s*$/m).slice(1)) {
    const name = /^name = "([^"]+)"$/m.exec(pkg)[1];
    if (!result.has(name)) result.set(name, new Set());
    result.get(name).add(/^version = "([^"]+)"$/m.exec(pkg)?.[1]);
  }
  return result;
}

function run(lock, {actualLock = lock, injectTarget, seeds = 64, churn = true, width = 16, stall = true, prime = 'initial', only, cpu = 0.01} = {}) {
  const g = graph(lock), old = order(g), bfs = old.names.slice(1), cut = plan(old, 8).flat();
  const current = lock === actualLock ? g : graph(actualLock);
  const before = versions(lock);
  const changed = new Set([...versions(actualLock)].filter(([k, vs]) =>
    [...vs].some(v => !before.get(k)?.has(v))).map(([k]) => k));
  const universe = new Set([...g.keys(), ...current.keys()]);
  const rows = [];
  for (let seed = 0; seed < seeds; seed++) {
    const rank = x => hash(seed + ':' + x);
    const lookup = new Map([...universe].map(x => [x, rank(x)]));
    const r = x => lookup.get(x);
    const actual = order(current, ds => ds.filter(x => !churn || rank('drop:' + x) % 100 >= 15)
      .sort((a, b) => r(a) - r(b)));
    const target = injectTarget ?? actual.names[1 + rank('') % (actual.names.length - 1)];
    const costs = new Map([...universe].map(x => [x, 1 + 8 * (rank('size:' + x) / 2 ** 32) ** 8]));
    const wheel = new Map([...universe].map(x => [x, 1 + (rank('wheel:' + x) % 1024) / 4096]));
    const primed = new Set(prime === 'initial' ? bfs : actual.names);
    for (const mode of ['cold', 'warm-full', 'warm-targeted']) {
      const opts = {
        width, cpu, idleLimit:4, maxActive:8, gated:true,
        rejections:new Map([[target, stall ? batches : []]]),
        // Cold skew ranges from 1 to 9 service units per Simple page.
        simple:x => mode === 'cold' || !primed.has(x) ? costs.get(x)
          : Number(mode === 'warm-full' || x === target),
        metadata:x => mode === 'cold' || (prime === 'initial' && changed.has(x)) ? wheel.get(x) : 0,
        rejectionTime:Number(mode === 'cold' || prime === 'initial'),
      };
      const baseline = play(actual, [], opts);
      for (const [strategy, h] of [['idle', bfs], ['cursor', bfs], ['cut', cut], ['cut+bfs', [...cut, ...bfs]],
        ['eager', bfs]]) {
        if (only && !only.includes(strategy)) continue;
        const result = play(actual, h, {...opts, cursor:strategy === 'cursor', eager:strategy === 'eager'});
        rows.push({seed, mode, target, strategy,
          stock:baseline.t, candidate:result.t,
          change:100 * (result.t / baseline.t - 1),
          extra:result.requests - baseline.requests, service:result.service - baseline.service,
          unused:result.unused});
      }
    }
  }
  return rows;
}

function summary(rows, field) {
  const a = rows.map(r => r[field]).sort((x, y) => x - y);
  const half = Math.floor(a.length / 2);
  const median = a.length % 2 ? a[half] : (a[half - 1] + a[half]) / 2;
  return [median, a[0], a.at(-1)].map(x => Math.round(100 * x) / 100);
}

module.exports = {run, checks, summary, versions};
if (require.main === module) {
  const {readFileSync} = require('node:fs');
  const args = process.argv.slice(2);
  if (!args.length) console.log({checks:checks()});
  for (const path of args) {
    for (const row of run(readFileSync(path, 'utf8'))) console.log(JSON.stringify({path, ...row}));
  }
}
