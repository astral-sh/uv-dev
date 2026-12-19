"use strict";
const {slotFloor, analyze} = require("./slot-floor.cjs");

function check(ok) { if (!ok) throw Error("assertion failed"); }
function near(a, b) { check(Math.abs(a - b) < 1e-6); }

function exact(jobs, loads) {
  if (!jobs.length) return Math.max(...loads);
  const [p, ...rest] = jobs;
  let best = Infinity;
  for (let i = 0; i < loads.length; i++) {
    if (loads.indexOf(loads[i]) !== i) continue;
    loads[i] += p;
    best = Math.min(best, exact(rest, loads));
    loads[i] -= p;
  }
  return best;
}

let exactChecks = 0;
function enumerate(jobs = []) {
  for (let width = 1; width <= 4; width++) {
    check(slotFloor(jobs, width) <= exact(jobs, Array(width).fill(0)));
    exactChecks++;
  }
  if (jobs.length < 8) {
    for (let p = jobs.at(-1) ?? 1; p <= 5; p++) enumerate([...jobs, p]);
  }
}
enumerate();

function log(width, events) {
  return [{ready:"replay", model:{width, latencyMs:20, bytesPerSecond:1000}},
    {summary:{requests:events.length, invalid:[]}}, ...events];
}
function full(queued, admitted, bytes, overhead = 0) {
  return {received:queued, queued, admitted, headers:admitted+20,
    finished:admitted+20+bytes+overhead, queuedBodyBytes:bytes, modeledServiceMs:20+bytes};
}
const events = [
  full(0, 0, 0),
  full(0, 0, 20),
  full(0, 22, 20),
  {received:0, queued:0, finished:12, cancelled:true, queuedBodyBytes:0},
  {received:70, queued:70, admitted:70, finished:80, cancelled:true, queuedBodyBytes:0}
];
const r = analyze(log(2, events));
near(r.proxySpanMs, 80);
near(r.sameCompletedWorkFloorMs, 60);
near(r.spanBreakdownMs.completedServiceAtCapacity, 50);
near(r.spanBreakdownMs.otherBusyIncludingCancellation, 5);
near(r.spanBreakdownMs.idleWithPendingRequests, 1);
near(r.spanBreakdownMs.idleWithoutPendingRequests, 24);

let seed = 12345;
const random = n => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) % n;
for (let trial = 0; trial < 5000; trial++) {
  const width = 1 + random(16), loads = Array(width).fill(0), events = [];
  let queued = 0, busy = 0, expectedSpanEnd = 0;
  const count = random(100);
  for (let i = 0; i < count; i++) {
    const slot = loads.indexOf(Math.min(...loads));
    let event;
    if (random(7) === 0) {
      event = {received:queued, queued, finished:queued+random(3),
        cancelled:true, queuedBodyBytes:0};
    } else {
      const admitted = Math.max(queued, loads[slot]) + random(3);
      event = full(queued, admitted, random(70), random(7));
      loads[slot] = event.finished;
      busy += event.finished - admitted;
    }
    events.push(event);
    expectedSpanEnd = Math.max(expectedSpanEnd, event.finished);
    queued += random(20);
  }
  const a = analyze(log(width, events)), b = a.spanBreakdownMs;
  near(a.proxySpanMs, expectedSpanEnd);
  near(busy / width, b.completedServiceAtCapacity + b.otherBusyIncludingCancellation);
  near(Object.values(b).reduce((x,y) => x + y, 0), a.proxySpanMs);
  check(a.spanAboveFloorMs >= -1e-6);
}

for (const bad of [
  log(0, []), log(1, [full(0, 0, 20), full(0, 0, 20)]),
  log(1, [full(1, 0, 0)]), log(1, [{...full(0, 0, 5), finished:24}]),
  log(1, [{...full(0, 0, 5), headers:19}]),
  log(1, [{...full(0, 0, 5), modeledServiceMs:26}])
]) {
  let rejected = false;
  try { analyze(bad); } catch { rejected = true; }
  check(rejected);
}
console.log({exactChecks, generatedTimelines:5000, invalidLogsRejected:6});
