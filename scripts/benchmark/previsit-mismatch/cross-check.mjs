import {resolve} from "node:path";
import {pathToFileURL} from "node:url";
import compare from "./cross-check.cjs";

const file = name => pathToFileURL(resolve(process.argv[2], name));
const {unpack} = await import(file("pack.mjs"));
const other = await import(file("simulate.mjs"));
const cases = unpack({pool: other.read("pool.jsonl"), index: other.read("index.json")});
console.log(compare(cases, other));
