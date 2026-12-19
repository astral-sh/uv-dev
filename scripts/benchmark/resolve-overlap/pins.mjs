import {readFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {join} from "node:path";

function scan(data, parent, child, skipYanked = false) {
    // PEP 440 order on the spellings present in these histories. Fail closed
    // if the input changes to include a spelling outside this subset.
    function rank(v) {
        const m = /^(\d+(?:\.\d+){0,3})(?:(a|b|rc)(\d+))?(?:\.post(\d+))?(?:\.dev(\d+))?$/.exec(v);
        if (!m) throw Error("Unsupported version " + v);
        const [, base, tag, pre, post, dev] = m;
        const release = base.split(".").map(Number);
        while (release.length < 4) release.push(0);
        const stage = {a: 0, b: 1, rc: 2}[tag] ?? (dev && post == null ? -1 : 3);
        return [...release, stage, Number(pre ?? 0), Number(post ?? -1), Number(dev ?? Number.MAX_SAFE_INTEGER)];
    }

    const ordered = name => Object.keys(data[name])
        .filter(v => data[name][v].files.length)
        .sort((a, b) => {
            const x = rank(a), y = rank(b);
            return y.map((n, i) => n - x[i]).find(d => d !== 0) ?? 0;
        });
    const stable = v => !/a|b|rc|dev/.test(v);
    const usable = (name, v) => stable(v) && data[name][v]?.files.some(f => !f.yanked);
    const parents = ordered(parent).filter(v => usable(parent, v));
    // The predictor's relaxed scan sees yanked versions and prereleases too.
    const children = ordered(child);
    const pin = v => data[parent][v].requires
        ?.map(d => d.replace(/[()\s]/g, ""))
        .find(d => d.startsWith(child + "==") && !d.includes(";"))
        ?.slice(child.length + 2);
    let tested = 0, hit = 0;
    const misses = [], transitions = [];
    for (let i = 0; i + 1 < parents.length; i++) {
        const newer = parents[i], older = parents[i + 1];
        const from = pin(newer), to = pin(older);
        if (!from || !to || from === to || !usable(child, from) || !usable(child, to)) continue;
        tested++;
        transitions.push([child, from, to]);
        const offset = children.indexOf(from) + 1;
        const neighbor = children.slice(offset, offset + 8).find(v => skipYanked ? usable(child, v) : stable(v));
        const wheels = data[child][neighbor]?.files.filter(f => f.filename.endsWith(".whl")) ?? [];
        if (neighbor === to && wheels.length === 1 && !wheels[0].yanked) {
            hit++;
        } else {
            misses.push({newer, older, from, to, neighbor: neighbor ?? null});
        }
    }
    return {parent, child, adjacentParentPairs: parents.length - 1, tested, hit, misses, transitions};
}

function inspectPins(data, edges) {
    const inspect = skipYanked => {
        const seen = new Set(), missed = new Set();
        const rows = edges.map(([p, c]) => {
            const {transitions, ...r} = scan(data, p, c, skipYanked);
            for (const triplet of transitions) seen.add(triplet.join("/"));
            for (const {from, to} of r.misses) missed.add([c, from, to].join("/"));
            return r;
        });
        const sum = key => rows.reduce((acc, row) => acc + row[key], 0);
        return {adjacencies: sum("adjacentParentPairs"), tested: sum("tested"),
            hits: sum("hit"), distinctTransitions: seen.size, distinctMisses: missed.size, rows};
    };
    return {stopAtIncompatible: inspect(false), stepPastYanks: inspect(true)};
}

const blobs = {
    "dagster": "ec29518080f7baca2087bc47d7201bbfdca293e3",
    "dagster-aws": "ceeeb936838c2f60c0f188685d84bc39b0d87016",
    "dagster-cloud": "b218f4ef6594da7f36687473157aa9e1f2fe6638",
    "dagster-cloud-cli": "c53d980d9201ffb84e121571e3cb3a5f76b092a1",
    "dagster-dbt": "e0fffc056fca4d8dd1546e6cd861851e2d40c18d",
    "dagster-dlt": "c90d89db03cfe0a0fc65d045b70369d27fc2426a",
    "dagster-fivetran": "657c5b00e9d99a01a86fe50e9729e6d24819a6e5",
    "dagster-graphql": "b081e6564f0d942a207eda3d7a33e0b251aa2cef",
    "dagster-hightouch": "fa5fd4df29a194dd291f38a091c017e0b61e11b7",
    "dagster-pipes": "311a67afa6652b04f1814e516ce0d9eb92888748",
    "dagster-sling": "0243e467573ae4d12b4a1b96e41c2b5e39b34e89",
    "dagster-webserver": "5ebf81c1dc2786ec84b0713fff46ee712388b885"
};
const edges = [
    ["dagster-webserver","dagster"],
    ["dagster-webserver","dagster-graphql"],
    ["dagster-graphql","dagster"],
    ["dagster","dagster-pipes"],
    ["dagster-cloud-cli","dagster"],
    ["dagster-cloud","dagster"],
    ["dagster-aws","dagster"],
    ["dagster-dbt","dagster"],
    ["dagster-hightouch","dagster"],
    ["dagster-sling","dagster"],
    ["dagster-dlt","dagster"],
    ["dagster-fivetran","dagster"]
];
const data = {};
for (const [name, blob] of Object.entries(blobs)) {
    const bytes = readFileSync(join(process.argv[2], name + ".json"));
    const digest = createHash("sha1").update("blob " + bytes.length + "\0").update(bytes).digest("hex");
    if (digest !== blob) throw Error("Unexpected snapshot for " + name);
    data[name] = Object.fromEntries(Object.entries(JSON.parse(bytes)).map(([v, {info, urls}]) =>
        [v, {requires: info?.requires_dist, files: urls}]));
}
console.log(JSON.stringify(inspectPins(data, edges), null, 2));
