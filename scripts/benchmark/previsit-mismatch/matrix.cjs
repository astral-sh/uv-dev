"use strict";

const {plan, costs, run} = require("./engine.cjs");
const {solve} = require("./solver.cjs");
const dify = require("./corpus/dify.cjs"), langflow = require("./corpus/langflow.cjs");
const {denseCases} = require("./corpus/interior.cjs");
const {enriched} = require("./corpus/newer.cjs");

const profiles = {
    "rounds": {},
    "few": {
        "slots": 4
    },
    "reverse": {
        "tie": "reverse"
    },
    "warm": {
        "prime": true,
        "cpu": 0.01,
        "cacheCost": 0.05
    },
    "late": {
        "prime": true,
        "list": 20,
        "metadata": 20,
        "cacheCost": 5
    },
    "shared": {
        "rate": 10,
        "cpu": 0.01
    },
    "narrow": {
        "rate": 1,
        "cpu": 0.01
    },
    "half": {
        "rate": 10,
        "cpu": 0.01,
        "coverage": 0.5
    },
    "loaded": {
        "rate": 1,
        "slots": 8,
        "cpu": 0.2
    }
};
const modes = {
    stock:          {policy: "stock"},
    defer:          {policy: "novel"},
    adjacent:       {policy: "predict"},
    pair:           {policy: "predict-novel"},
    range:          {policy: "stock", mismatch: true},
    rangeAdjacent:  {policy: "predict", mismatch: true},
    combined:       {policy: "predict-novel", mismatch: true},
    checked:        {policy: "predict-novel", mismatch: true, parent: "check"},
    intersect:      {policy: "predict-novel", mismatch: true, parent: "intersect"},
    rangeChecked:   {policy: "stock", mismatch: true, parent: "check"},
    pin:            {policy: "stock", mismatch: true, strong: false, reserve: 0, lazy: false},
    unreserved:     {policy: "predict-novel", mismatch: true, reserve: 0},
    blind:          {policy: "stock", mismatch: true, always: true},
};

async function corpus(dataset, read) {
    if (dataset === "dify") return dify.corpus(read);
    const source = await langflow.corpus(read);
    if (dataset === "sparse") return source;
    if (dataset === "interior") return {...source, cases: denseCases(source)};
    if (dataset === "newer") return {...source, cases: (await enriched(read)).cases};
    throw Error("Unknown dataset " + dataset);
}

function evaluate(c, events, {prime, allowed, ...params}, policies, primeEvents = events) {
    const config = {...costs(c, params), ...params};
    if (allowed) {
        const {eligible} = config;
        config.eligible = r => eligible(r) && allowed.has(r);
    }
    const plans = {}, results = {};
    const get = key => plans[key] ??= plan(c, events, key, config.eligible);
    if (prime) {
        const cache = new Set();
        run(primeEvents === events ? get("stock") : plan(c, primeEvents), {...config, remember: cache});
        config.cache = cache;
    }
    for (const name of policies) {
        const {policy, mismatch, ...args} = modes[name];
        const trace = get(policy);
        results[name] = {
            batch: trace.stats, ...run(trace, {...config, c: mismatch ? c : undefined, ...args})
        };
    }
    return results;
}

async function matrix(dataset, read, settings = {}) {
    const available = settings.pureWheels && await require("./corpus/availability.cjs")(read);
    const {cases, validation} = await corpus(dataset, read);
    const {
        tags = Object.keys(cases),
        upgrades = dataset === "dify"
            ? [null, "keep", "unstructured", "yarl", "aiohttp", "numpy"]
            : [null, "keep", "numpy", "langchain", "pydantic", "transformers", "httpx"],
        scenarios = ["rounds", "shared", "warm"],
        policies = Object.keys(modes), solver = {}, simulation = {}
    } = settings;
    const rows = [];
    for (const tag of tags) {
        const c = cases[tag], expected = validation[tag];
        const allowed = available && available(c);
        for (const upgrade of upgrades) {
            const events = [];
            const {solution, stats} = solve(c, {...solver, upgrade, events});
            if (!solution || stats.attempts !== events.filter(e => !e.pre && e.r).length)
                throw Error("Invalid solve or trace");
            if (upgrade === "keep" &&
                Object.keys({...expected, ...solution}).some(n => solution[n] !== expected[n]))
                throw Error("Preference mismatch " + tag);
            let primeEvents = events;
            if (Object.keys(solver).length) {
                primeEvents = [];
                solve(c, {upgrade, events: primeEvents});
            }
            for (const profile of scenarios) {
                if (!profiles[profile]) throw Error("Unknown profile " + profile);
                for (const seed of settings.seeds || [undefined]) {
                    const varied = seed === undefined ? {} : {seed};
                    const params = {...profiles[profile], ...simulation, ...varied, allowed};
                    const results = evaluate(c, events, params, policies, primeEvents);
                    rows.push({dataset, tag, upgrade, profile, ...varied, stats, results});
                }
            }
        }
    }
    return rows;
}

function wheels(read, {
    scenarios = ["rounds", "shared", "warm"], policies = Object.keys(modes),
    solvers = {stock: {}, ancestor: {proxy:true, path:true}}, simulation = {}
} = {}) {
    const {prepareTrace, inputs} = require("./holdout/trace.cjs");
    const rows = [];
    for (const [tag, roots] of Object.entries(inputs.cases)) {
        const trace = prepareTrace(read, roots), base = trace();
        for (const [solver, config] of Object.entries(solvers)) {
            const r = Object.keys(config).length ? trace(config) : base;
            if (r.stats.sat !== base.stats.sat) throw Error("satisfiability mismatch");
            const selectionDelta = Object.keys({...r.chosen, ...base.chosen})
                .filter(n => r.chosen[n] !== base.chosen[n])
                .map(n => [n, base.chosen[n], r.chosen[n]]);
            for (const profile of scenarios) {
                if (!profiles[profile]) throw Error("Unknown profile " + profile);
                const params = {...profiles[profile], ...simulation};
                const results = evaluate(r.c, r.events, params, policies, base.events);
                rows.push({dataset:"wheels", tag, solver, profile, stats:r.stats, selectionDelta, results});
            }
        }
    }
    return rows;
}

module.exports = {matrix, wheels, evaluate, corpus, modes, profiles};
