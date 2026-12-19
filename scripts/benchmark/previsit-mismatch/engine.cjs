"use strict";

// Pick the next stable release in one bounded version-map scan.
function privateNext(versions, current, mask) {
    mask &= (current.bit - 1n) & ~1n;
    if (!mask) return;
    const minimum = mask & -mask;
    for (let i = versions.indexOf(current) + 1, left = 8; i < versions.length && left; i++) {
        const r = versions[i];
        if (r.bit < minimum) break;
        if (r.bit > mask) continue;
        left--;
        if ((r.bit & mask) && !/\d(?:a|b|rc|\.?dev)\d/i.test(r.v)) return r;
    }
}

// Convert solver events into synchronous probes, requests to enqueue, and waits.
// p is the package index (0 for the root). r is an optional release record.
function plan({pkgs}, events, policy = "stock", eligible = () => true) {
    const ops = [], tried = pkgs.map(() => new Set());
    const last = new Map(), refill = new Map();
    const stats = { batches: 0, repeated: 0, probes: 0, enqueues: 0, hits: 0, solos: 0 };
    const adjacent = policy.startsWith("predict");
    for (const {p, r, pre, range, fixed = -1n, deps, payload, proxy} of events) {
        if (pre) {
            ops.push(["pre", p, r, range]);
            continue;
        }
        if (p) ops.push(["waitList", p]);
        if (!r) continue;
        if (p && !proxy) ops.push(["demand", p, r]);
        if (p && !proxy && !payload) {
            const seen = tried[p], k = seen.size, previous = last.get(p) || 0;
            const due = [5, 10, 20].some(n => k >= n && previous < n) || k >= 20 && k - previous >= 20;
            const defer = policy.endsWith("novel") && seen.has(r);
            const versions = pkgs[p].releases;
            if (due && !defer && policy !== "none") {
                stats.batches++;
                if (seen.has(r)) stats.repeated++;
                last.set(p, k);
                refill.delete(p);
                const count = Math.min(k, 50);
                let fallback = false, mask = range, boundary = r.bit;
                for (let i = 0; i < count; i++) {
                    stats.probes++;
                    const next = versions.find(s => fallback
                        ? s.bit < boundary && (fixed & s.bit)
                        : mask & s.bit);
                    if (!next) {
                        if (fallback) break;
                        fallback = true;
                        continue;
                    }
                    mask &= ~next.bit;
                    boundary = next.bit;
                    stats.enqueues++;
                    if (seen.has(next)) stats.hits++;
                    ops.push(["meta", p, next]);
                    if (adjacent && i === count - 1 && count < 40) refill.set(p, next);
                }
            } else if (adjacent) {
                const start = k === 1 && r.bit < [...seen][0].bit;
                const resume = k >= 2 && k < 40 && refill.get(p) === r;
                if (start || resume) {
                    refill.delete(p);
                    stats.probes++;
                    let next = privateNext(versions, r, range);
                    if (!next) {
                        stats.probes++;
                        next = privateNext(versions, r, fixed);
                    }
                    if (next && eligible(next)) {
                        stats.solos++;
                        refill.set(p, next);
                        ops.push(["optional", p, next]);
                    }
                }
            }
            seen.add(r);
        }
        if (p && !proxy) ops.push(["waitMeta", p, r]);
        for (const [q] of deps) if (q) ops.push(["list", q]);
    }
    return {ops, stats};
}

// All simulated times use milliseconds. Size is bytes and bandwidth is bytes/ms.
// A numeric key identifies a listing and a release object identifies metadata.
function run({ops}, {
    slots = 50, cpu = 0, list = 20, metadata = 20, cacheCost = 0, cache = new Set(),
    size = () => 0, bandwidth = 1, eligible = () => true, remember, tie = "forward",
    c, floor = 4, lazy = true, strong = true, parent = 'ignore', always = false, budget = 3,
    max = 8, reserve = max / 2, oracle = false, log
} = {}) {
    const reusedAfterClose = new Set();
    const jobs = new Map(), observed = new Map(), required = new Map();
    const active = new Set(), queue = [], used = new Set();
    let tracking = !lazy, now = 0, activeNet = 0, unclaimed = 0, head = 0, ending = false;
    const counts = {
        listWait: 0, metadataWait: 0, issued: 0, served: 0, bytes: 0, hits: 0, unused: 0,
        peak: 0, blocked: 0, canceled: 0, canceledBytes: 0,
        observations: 0, listingTimers: 0, starts: 0, checks: 0, picks: 0, spec: 0
    };
    if (oracle) {
        for (const [op, p, r] of ops) {
            if (op !== "waitMeta") continue;
            if (!required.has(p)) required.set(p, new Set());
            required.get(p).add(r);
        }
    }

    let callbackId = 0;
    function receive(job, callback) {
        if (job.done) callback();
        else {
            if (tie === "registered") job.rank ??= ++callbackId;
            job.callbacks.push(callback);
        }
    }

    function admit() {
        while (head < queue.length && activeNet < slots) {
            const job = queue[head++];
            if (ending && job.optional) continue;
            activeNet++;
            counts.served++;
            job.ready = now + job.latency;
            active.add(job);
        }
    }

    function post(key, optional = false) {
        const previous = jobs.get(key);
        if (previous) {
            if (previous.optional && !optional) {
                previous.optional = false;
                unclaimed--;
            }
            return previous;
        }
        if (optional) {
            if (ending || unclaimed >= max || slots - activeNet < 2 || !eligible(key)) {
                counts.blocked++;
                return;
            }
            counts.peak = Math.max(counts.peak, ++unclaimed);
        }
        const listing = typeof key === "number", local = cache.has(key) || reusedAfterClose.has(key);
        const latency = local ? cacheCost : listing ? list : metadata;
        const length = local ? 0 : size(key);
        const job = { key, optional, local, latency, length, remaining: length,
            callbacks: [], done: latency === 0 && length === 0 };
        jobs.set(key, job);
        log?.(key, now, "post", optional);
        if (local) {
            counts.hits++;
            if (!job.done) {
                job.ready = now + latency;
                active.add(job);
            }
        } else if (!job.done) {
            counts.issued++;
            queue.push(job);
            admit();
        }
        if (oracle && listing && required.has(key)) {
            receive(job, () => { for (const r of required.get(key)) post(r); });
        }
        return job;
    }

    // Stream bodies that are ready at the same time share the bottleneck equally.
    // Advance to the next latency expiry, transfer completion or solver deadline.
    function service(limit) {
        let time = Infinity, count = 0, minimum = Infinity;
        for (const job of active) {
            if (job.ready > now) time = Math.min(time, job.ready);
            else if (!job.remaining) time = now;
            else {
                count++;
                minimum = Math.min(minimum, job.remaining);
            }
        }
        const completion = count ? now + minimum * count / bandwidth : Infinity;
        time = Math.min(time, completion);
        const end = Math.min(time, limit);
        if (end === Infinity) return false;
        if (count) {
            const share = end === completion ? minimum : Math.min(minimum, (end - now) * bandwidth / count);
            for (const job of active) {
                if (job.ready <= now && job.remaining) {
                    job.remaining -= share;
                    counts.bytes += share;
                }
            }
        }
        now = end;
        if (time > limit) return false;
        const done = [];
        for (const job of active) {
            if (job.ready > now || job.remaining) continue;
            active.delete(job);
            if (!job.local) activeNet--;
            job.done = true;
            log?.(job.key, now, "complete", job.optional);
            done.push(job);
        }
        admit();
        if (tie === "registered") {
            done.sort((a, b) => (a.rank ?? Infinity) - (b.rank ?? Infinity));
        }
        if (tie === "reverse") done.reverse();
        for (const job of done) for (const callback of job.callbacks) callback();
        return true;
    }

    function wait(job) {
        const start = now;
        while (!job.done) {
            if (!service(Infinity)) throw Error("deadlock");
        }
        return now - start;
    }

    function slow(start) {
        if (now - start < floor) return false;
        tracking = true;
        return true;
    }

    function observe(p, r, mask) {
        if (!c || !tracking) return;
        counts.observations++;
        if (strong) {
            const interval = (1n << BigInt(mask.toString(2).length)) - (mask & -mask);
            if (interval !== mask || mask === (c.pkgs[p].full & ~1n)) {
                observed.delete(p);
                return;
            }
        }
        observed.set(p, {r, range: mask});
    }

    function excluded([q, range]) {
        counts.checks++;
        const prior = observed.get(q);
        return prior && !(prior.r.bit & range) && (!strong || !(prior.range & range));
    }

    function watch(job, p, range, depth) {
        if (!c || depth >= budget || ending) return;
        const first = depth === 0, start = now;
        if (first) counts.starts++;
        receive(job, () => {
            if (!job.done || !jobs.get(p)?.done) throw Error("prediction before arrival");
            if (ending || first && (!slow(start) || slots - activeNet < 2)) return;
            if (unclaimed >= max - reserve) return;
            const release = job.key;
            if (!always && !release.deps.slice(0, 128).some(excluded)) return;
            if (slots - activeNet < 2) return;
            counts.picks++;
            const latest = observed.get(p)?.range ?? -1n;
            const mask = parent === "intersect" ? range & latest : range;
            const next = privateNext(c.pkgs[p].releases, release, mask);
            if (next && (parent === "ignore" || (next.bit & latest)) && !jobs.has(next)) {
                const prediction = post(next, true);
                if (prediction) {
                    counts.spec++;
                    watch(prediction, p, range, depth + 1);
                }
            }
        });
    }

    function previsit(p, r, range) {
        const listing = jobs.get(p);
        if (!listing) throw Error("listing not registered");
        if (oracle) return;
        const timer = c && !tracking, start = now;
        if (timer) counts.listingTimers++;
        receive(listing, () => {
            if (timer) slow(start);
            if (!r) return;
            observe(p, r, range);
            const old = jobs.get(r);
            if (!old || old.optional) watch(post(r), p, range, 0);
        });
    }

    for (const [kind, p, r, range] of ops) {
        if (kind === "list") post(p);
        else if (kind === "waitList") {
            counts.listWait += wait(post(p));
            const deadline = now + cpu;
            while (service(deadline)) {}
        } else if (kind === "waitMeta") {
            used.add(r);
            counts.metadataWait += wait(post(r));
        } else if (kind === "pre") previsit(p, r, range);
        else if (!oracle) post(r, kind === "optional");
    }

    const solved = now;
    ending = true;
    const unneeded = new Set();
    // Drop the private receivers. A pre-visit still waiting for its listing
    // may make a regular request for the same key during the drain.
    for (const [key, job] of jobs) {
        if (!job.optional) continue;
        jobs.delete(key);
        if (active.delete(job) && !job.local) activeNet--;
        if (job.done) {
            reusedAfterClose.add(key);
            remember?.add(key);
        } else {
            counts.canceled++;
            counts.canceledBytes += job.length - job.remaining;
        }
        unneeded.add(key);
    }
    admit();
    while (service(Infinity)) {}
    for (const [key, job] of jobs) {
        if (!job.done) throw Error("incomplete drain");
        remember?.add(key);
        if (typeof key !== "number" && !used.has(key)) unneeded.add(key);
    }
    counts.unused = unneeded.size;
    return {solved, end: now, ...counts};
}

// Deterministic sensitivity inputs. Payload lengths are synthetic.
function costs(c, {coverage = 1, rate, seed = 0, side = 8, listing = 64, uniform = false}) {
    function hash(s) {
        let h = 2166136261 ^ seed;
        for (const ch of s) h = Math.imul(h ^ ch.charCodeAt(0), 16777619);
        h = Math.imul(h ^ (h >>> 16), 0x7feb352d);
        h = Math.imul(h ^ (h >>> 15), 0x846ca68b);
        return (h ^ (h >>> 16)) >>> 0;
    }
    function bytes(kib, key) {
        const scale = uniform ? 1 : 0.25 * 2 ** (hash(key) / 2 ** 30);
        return Math.ceil(1024 * kib * scale);
    }
    const lengths = new Map(), available = new Set();
    c.pkgs.forEach(({releases}, p) => {
        const name = c.names[p], predict = hash("coverage:" + name) / 2 ** 32 < coverage;
        if (rate) lengths.set(p, bytes(listing, name));
        for (const r of releases) {
            if (rate) lengths.set(r, bytes(side, name + "==" + r.v));
            if (predict) available.add(r);
        }
    });
    const payload = rate ? {size: k => lengths.get(k), bandwidth: rate * 2 ** 20 / 1000} : {};
    return {...payload, eligible: k => available.has(k)};
}

module.exports = {run, plan, costs};
