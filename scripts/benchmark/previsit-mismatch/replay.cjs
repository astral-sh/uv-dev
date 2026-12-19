"use strict";

const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const {execFileSync} = require("node:child_process");
const {createHash} = require("node:crypto");
const {releasePins} = require("./corpus/newer.cjs");
const wheelHashes = require("./holdout/hashes.cjs");
const {matrix, wheels} = require("./matrix.cjs");

const [dataset, json, format = "jsonl"] = process.argv.slice(2), env = process.env;
if (!["dify", "sparse", "interior", "newer", "wheels"].includes(dataset) ||
    !["jsonl", "csv"].includes(format)) {
    throw Error("Usage: node replay.cjs {dify|sparse|interior|newer|wheels} [settings-json] [jsonl|csv]");
}
const settings = JSON.parse(json || "{}");
const main = dataset === "dify" ? "DIFY" : "LANGFLOW";
const extra = new Set(releasePins.map(([, hash]) => hash));
const cache = new Map(), sha256 = s => createHash("sha256").update(s).digest("hex");

function git(variable, ref) {
    if (!env[variable]) throw Error("Missing path in " + variable);
    return execFileSync("git", ["-C", env[variable], "cat-file", "blob", ref], {maxBuffer: 2**28});
}

function readBlob(hash) {
    if (!cache.has(hash)) {
        const repo = extra.has(hash) ? "PYPI_DATA" : main;
        const b = env.BLOBS ? readFileSync(join(env.BLOBS, hash)) : git(repo, hash);
        const got = createHash("sha1").update("blob " + b.length + "\0").update(b).digest("hex");
        if (got !== hash) throw Error("Git blob mismatch " + hash);
        cache.set(hash, b.toString("utf8"));
    }
    return cache.get(hash);
}

function readWheel(name) {
    if (!cache.has(name)) {
        const file = sha256(name).slice(0, 2) + ".json";
        const ref = "e72a0d5d535bde034717a175c8228c237b18449c:wheel/" + file;
        const b = env.WHEELS ? readFileSync(join(env.WHEELS, file)) : git("PYPI_DEPS_DB", ref);
        const entries = JSON.parse(b.toString("utf8"));
        for (const n of Object.keys(wheelHashes)) {
            if (Object.hasOwn(entries, n)) {
                if (sha256(JSON.stringify(entries[n])) !== wheelHashes[n]) throw Error("Wheel mismatch " + n);
                cache.set(n, entries[n]);
            }
        }
        if (!cache.has(name)) throw Error("Missing wheel entry " + name);
    }
    return cache.get(name);
}

module.exports = (async () => {
    const rows = dataset === "wheels"
        ? wheels(readWheel, settings)
        : await matrix(dataset, readBlob, settings);
    if (format === "csv") console.log(require("./summary.cjs")(rows));
    else for (const row of rows) console.log(JSON.stringify(row));
})();
