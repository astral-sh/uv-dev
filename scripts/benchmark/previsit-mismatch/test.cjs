"use strict";

const {plan, run} = require("./engine.cjs");
const {solve} = require("./solver.cjs");
const {compile, specifiers} = require("./corpus/langflow.cjs");

function near(a, b) {
    if (!Number.isFinite(a) || Math.abs(a - b) > 1e-7) throw Error(a + " != " + b);
}

// Closed-form completion times for simultaneous transfers of different lengths.
for (let n = 1; n <= 40; n++) {
    const lengths = Array.from({length: n}, (_, i) => (i * 113 + n) % 257 + 1);
    const ops = lengths.map((_, i) => ["list", i]);
    const list = 11, bandwidth = 9, done = [];
    const options = {list, bandwidth, size: i => lengths[i], log(i, t, event) {
        if (event === "complete") done[i] = t;
    }};
    const parallel = run({ops}, options);
    const sum = v => v.reduce((a, b) => a + b, 0);
    near(parallel.bytes, sum(lengths));
    near(parallel.end, list + parallel.bytes / bandwidth);
    lengths.forEach((v, i) => {
        const sent = sum(lengths.map(u => Math.min(v, u)));
        near(done[i], list + sent / bandwidth);
    });

    const serial = run({ops}, {...options, slots: 1});
    near(serial.bytes, sum(lengths));
    lengths.forEach((_, i) => {
        near(done[i], list * (i + 1) + sum(lengths.slice(0, i + 1)) / bandwidth);
    });
}

{
    const small = {size: 5}, large = {size: 100};
    const ops = [["optional", 1, large], ["waitMeta", 2, small]];
    const options = {metadata: 1, bandwidth: 2, size: key => key.size};
    const unused = run({ops}, options);
    near(unused.end, 6);
    near(unused.canceled, 1);
    near(unused.canceledBytes, 5);
    near(unused.bytes, 10);

    ops.push(["waitMeta", 1, large]);
    const claimed = run({ops}, options);
    near(claimed.served, 2);
    near(claimed.canceled, 0);
    near(claimed.bytes, 105);
    near(claimed.end, 53.5);

    const cache = new Set();
    run({ops}, {...options, remember: cache});
    const hit = run({ops}, {...options, cache, cacheCost: 1});
    near(hit.bytes, 0);
    near(hit.hits, 2);
    near(hit.end, 1);
}

function example(root, records, opts = {}) {
    const all = Object.fromEntries(records.map(([name, v, deps = []]) =>
        [name + "@" + v, {name, v, deps}]));
    const c = compile(all, {case: {root, locked: {}}}, specifiers()).case;
    const events = [];
    const {stats, solution} = solve(c, {events});
    const trace = plan(c, events);
    const flexible = run(trace, {c, ...opts, strong: false});
    const strict = run(trace, {c, ...opts, strong: true});
    const stock = run(trace, opts);
    return {flexible, strict, stock, stats, solution};
}

{
    const records = [
        ["a", "2", [["b", "==1"]]], ["a", "1"], ["b", "2"], ["b", "1"],
        ["c", "1", [["d", "==1"]]], ["d", "1"]
    ];

    // The newest b conflicts with a. The solver can downgrade b and keep a.
    const flexible = example([["a", "*"], ["b", "*"]], records, {
        size: k => typeof k === "number" ? 0 : 8
    });
    near(flexible.stats.jumps, 0);
    near(flexible.stock.end, 84);
    near(flexible.flexible.end, 92);
    near(flexible.strict.end, 84);
    near(flexible.strict.issued, flexible.stock.issued);

    // Now b is pinned. Metadata for a's next release can overlap the work on d.
    const pinned = example([["c", "*"], ["a", "*"], ["b", "==2"]], records);
    near(pinned.stock.end, 100);
    near(pinned.strict.end, 80);
    near(pinned.strict.issued, pinned.stock.issued);
    near(pinned.strict.spec, 1);
    if (pinned.solution.a !== "1") throw Error("unexpected solution");
}

{
    // p forces a==2, so it's c that must change. It is unhelpful to prefetch a==1.
    const root = [["c", "*"], ["a", "*"], ["p", "*"]];
    const records = [
        ["a", "2.0", [["b", "==1"]]], ["a", "1"], ["b", "2"], ["b", "1"],
        ["c", "2", [["b", "==2"], ["p", "==2"]]],
        ["c", "1", [["b", "==1"], ["p", "==2"]]],
        ["p", "2", [["a", "==2.0"]]]
    ];
    const size = key => typeof key === "number" ? 0 : key.v === "2.0" ? 10 : 3;
    const solve = parent => example(root, records, {list: 2, size, parent});
    const stale = solve("ignore");
    if (stale.solution.c !== "1" || stale.solution.a !== "2.0") throw Error("unexpected solution");
    near(stale.stock.end, 64);
    near(stale.strict.end, 67);
    near(stale.strict.issued, 11);

    for (const mode of ["check", "intersect"]) {
        const guarded = solve(mode);
        near(guarded.strict.end, 64);
        near(guarded.strict.issued, 10);
        near(guarded.strict.spec, 0);
    }
}

{
    // Close optional receivers before draining outstanding regular requests.
    const large = {size: 8}, small = {size: 1};
    const ops = [
        ["optional", 1, large], ["list", 1], ["pre", 1, large], ["waitMeta", 2, small]
    ];
    const size = key => typeof key === "number" ? 0 : key.size;
    const result = run({ops}, {list: 5, metadata: 0, size});
    near(result.solved, 2);
    near(result.canceledBytes, 1);
    near(result.end, 13);
    near(result.bytes, 10);
    near(result.served, 4);
}
