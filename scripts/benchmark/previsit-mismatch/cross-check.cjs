"use strict";

const {run, plan} = require("./engine.cjs");
const {solve} = require("./solver.cjs");

function compare(cases, {traceCase, stripped, replay}) {
    const counts = {matched: 0, tieSensitive: 0, affectedTags: new Set()};
    for (const [tag, c] of Object.entries(cases)) {
        for (const upgrade of [null, "keep", "numpy", "langchain", "pydantic", "transformers", "httpx"]) {
            const events = [];
            solve(c, {events, upgrade});
            const trace = stripped(traceCase(c, tag, upgrade, false));
            for (const distinct of [false, true]) {
                const other = replay(trace, "stock", {distinct, rate: Infinity, slots: 50, latency: 20});
                const ops = plan(c, events, distinct ? "novel" : "stock");
                const aligned = run(ops, {tie: "registered"});
                if (aligned.end !== other.modeledDrainedMs || aligned.served !== other.requests) {
                    throw Error("Mismatch: " + [tag, upgrade, distinct].join(" "));
                }
                counts.matched++;
                if (run(ops).end !== aligned.end) {
                    counts.tieSensitive++;
                    counts.affectedTags.add(tag);
                }
            }
        }
    }
    return {...counts, affectedTags: [...counts.affectedTags]};
}

module.exports = compare;
