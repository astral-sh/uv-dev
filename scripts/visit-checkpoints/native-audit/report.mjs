// SPDX-License-Identifier: MPL-2.0
import {createHash} from "node:crypto"
import {readFileSync} from "node:fs"
import {report,compare} from "./reader.mjs"

const inputs=process.argv.slice(2)
if(inputs.length<1 || inputs.length>2) throw Error("Usage: node report.mjs stock.log [combined.log]")
const runs=inputs.map(path=>report(readFileSync(path,"utf8")))
const rows=runs.map(solves=>solves.map(({sequence,...rest})=>({
  ...rest,behaviorSha256:createHash("sha256").update(sequence.join("")).digest("hex")
})))
console.log(JSON.stringify(rows,null,2))
if(inputs.length===2) compare(...runs)
if(runs.flat().some(s=>s.status!=="ok")) process.exitCode=1
