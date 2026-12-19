#!/usr/bin/env node
// Analyze replay JSONL after timing. All durations are on the proxy clock.
"use strict";

function slotFloor(jobs, width) {
  const prefix = [0];
  for (const p of [...jobs].sort((a, b) => b - a)) prefix.push(prefix.at(-1) + p);
  let floor = prefix.at(-1) / width;
  // Of the kW+1 longest responses, some slot must serve at least k+1.
  for (let k = 0, n = 1; n <= jobs.length; k++, n += width) {
    floor = Math.max(floor, prefix[n] - prefix[n - (k + 1)]);
  }
  return floor;
}

function analyze([ready, final, ...events]) {
  if (ready?.ready !== "replay" || final?.summary?.invalid?.length !== 0 ||
      final.summary.requests !== events.length) throw Error("Incomplete or invalid replay");
  const {width, latencyMs, bytesPerSecond} = ready.model;
  if (!Number.isSafeInteger(width) || width <= 0 || !Number.isFinite(latencyMs) ||
      latencyMs < 0 || !Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) {
    throw Error("Invalid network parameters");
  }
  const timeline = new Map(), jobs = [];
  let completeBytes = 0, cancelledBytes = 0;
  function point(t, active = 0, pending = 0) {
    const [a, p] = timeline.get(t) ?? [0, 0];
    timeline.set(t, [a + active, p + pending]);
  }
  for (const e of events) {
    const {received, queued, admitted, headers, finished, queuedBodyBytes: bytes} = e;
    const times = [received, queued, admitted, headers, finished].filter(t => t !== undefined);
    if (received === undefined || finished === undefined || e.error ||
        !Number.isSafeInteger(bytes) || bytes < 0 ||
        (admitted !== undefined && queued === undefined) ||
        (headers !== undefined && admitted === undefined) ||
        (headers === undefined && bytes > 0) ||
        times.some((t, i) => !Number.isFinite(t) || (i > 0 && t < times[i - 1]))) {
      throw Error("Invalid event " + JSON.stringify(e));
    }
    if (e.cancelled) {
      cancelledBytes += bytes;
    } else {
      const cost = latencyMs + 1000 * bytes / bytesPerSecond;
      const eps = Math.max(1e-6, cost * 1e-12);
      if (headers === undefined || !Number.isFinite(e.modeledServiceMs) ||
          Math.abs(cost - e.modeledServiceMs) > eps ||
          headers - admitted < latencyMs - eps || finished - admitted < cost - eps) {
        throw Error("Incomplete or unpaced event " + JSON.stringify(e));
      }
      completeBytes += bytes;
      jobs.push(cost);
    }
    point(received);
    point(finished);
    if (queued !== undefined) {
      point(queued, 0, 1);
      point(admitted ?? finished, 0, -1);
    }
    if (admitted !== undefined) {
      point(admitted, 1);
      point(finished, -1);
    }
  }

  let active = 0, pending = 0, busy = 0, idleQueued = 0, idleEmpty = 0;
  const ticks = [...timeline.keys()].sort((a, b) => a - b);
  for (const [i, t] of ticks.entries()) {
    const step = i ? (t - ticks[i - 1]) / width : 0;
    busy += active * step;
    if (pending) idleQueued += (width - active) * step;
    else idleEmpty += (width - active) * step;
    const [a, p] = timeline.get(t);
    active += a;
    pending += p;
    if (active < 0 || active > width || pending < 0) throw Error("Invalid pool occupancy");
  }
  const service = jobs.reduce((a, p) => a + p, 0) / width;
  const span = events.length ? ticks.at(-1) - ticks[0] : 0;
  const floor = slotFloor(jobs, width);
  return {
    completeRequests: jobs.length, completeBodyBytesQueued: completeBytes,
    cancelledRequests: events.length - jobs.length, cancelledBodyBytesQueued: cancelledBytes,
    proxySpanMs: span, sameCompletedWorkFloorMs: floor, spanAboveFloorMs: span - floor,
    spanBreakdownMs: {
      completedServiceAtCapacity: service,
      otherBusyIncludingCancellation: busy - service,
      idleWithPendingRequests: idleQueued,
      idleWithoutPendingRequests: idleEmpty
    }
  };
}

module.exports = {slotFloor, analyze};
if (require.main === module) {
  const log = require("node:fs").readFileSync(process.argv[2] ?? 0, "utf8").trimEnd();
  console.log(JSON.stringify(analyze(log.split("\n").map(s => JSON.parse(s))), null, 2));
}
