'use strict';

// Discrete-event playback of one solve with no rejected versions. All stock
// work is FIFO. Cached jobs with zero duration are ready immediately.
// A hinted name is promoted to stock priority when visited through its parent.
// The "eager" comparison instead queues every hint before the first dispatch.
function play({names, p}, hints, {
  width = 16, idleLimit = 1, simple = () => 1, metadata = () => 1,
  cpu = 0, eager = false, rejections = new Map(), rejectionTime = 1, gated = false, maxActive = Infinity, cursor = false,
} = {}) {
  const rejects = new Map([...rejections].map(([k,v]) => [k, [...v]]));
  const child = p.map(() => []);
  for (let i = 1; i < p.length; i++) child[p[i]].push(names[i]);
  let t = 0, step = 1, nextCPU = Infinity, speculative = 0;
  const waiting = [], running = [], work = new Map();
  const count = {requests:0, background:0, service:0, unused:0};
  const get = x => {
    if (!work.has(x)) work.set(x, {x, needed:false, index:0, meta:0});
    return work.get(x);
  };
  function done(w, key) {
    if (key === 'reject') {
      if (--w.pending === 0) w.meta = 2;
    } else w[key] = 2;
    if (key === 'index' && w.needed) enqueue(w, 'meta');
  }
  function launch(job, bg) {
    const {w, key, duration} = job;
    count.requests++;
    count.background += Number(bg);
    count.service += duration;
    speculative += Number(bg);
    running.push({end:t + duration, w, key, bg});
  }
  function enqueue(w, key, bg = false) {
    if (w[key]) return;
    w[key] = 1;
    const duration = key === 'index' ? simple(w.x) : metadata(w.x);
    if (!duration) done(w, key);
    else if (bg) launch({w, key, duration}, true);
    else waiting.push({w, key, duration});
  }
  let hint = 0;
  const positions = cursor && new Map(hints.map((x, i) => [x, i]));
  function expand(i) {
    for (const x of child[i]) {
      const w = get(x);
      if (cursor && positions.has(x)) hint = Math.max(hint, positions.get(x) + 1);
      w.needed = true;
      if (w.index === 2) enqueue(w, 'meta');
      else enqueue(w, 'index');
    }
  }
  expand(0);
  if (eager) for (const x of hints) enqueue(get(x), 'index');
  let head = 0;
  while (step < p.length) {
    const current = get(names[step]);
    if (nextCPU === Infinity && current.meta === 2) {
      const batch = rejects.get(current.x)?.shift();
      if (batch) {
        gated = false;
        if (!rejectionTime) continue;
        current.meta = 1;
        current.pending = batch;
        for (let j = 0; j < batch; j++) {
          waiting.push({w:current, key:'reject', duration:rejectionTime});
        }
      } else nextCPU = t + cpu;
    }
    if (nextCPU === t) {
      expand(step++);
      nextCPU = Infinity;
      continue;
    }
    while (running.length < width && head < waiting.length) launch(waiting[head++], false);
    while (!gated && running.length < maxActive && !eager && running.length < width && speculative < idleLimit && hint < hints.length) {
      enqueue(get(hints[hint++]), 'index', true);
    }
    t = nextCPU;
    for (const job of running) if (job.end < t) t = job.end;
    if (!Number.isFinite(t)) throw Error('stuck');
    let keep = 0;
    for (const job of running) {
      if (job.end === t) {
        speculative -= Number(job.bg);
        done(job.w, job.key);
      } else running[keep++] = job;
    }
    running.length = keep;
  }
  for (const w of work.values()) if (!w.needed && w.index) count.unused++;
  return {t, ...count};
}

module.exports = play;
