// SPDX-License-Identifier: MPL-2.0
import {read,traceCase} from "./simulate.mjs"
import {unpack} from "./pack.mjs"
const cases=unpack({pool:read("pool.jsonl"),index:read("index.json")})
function expected(c,tag,upgrade) {
  const trace=traceCase(c,tag,upgrade,false)
  if(!trace.solution)throw Error("no solution")
  const {$root,...solution}=trace.solution
  const attempts=[]
  for(const {event,p,v} of trace.events)if(event==="select"){
    const releases=c.pkgs[c.names.indexOf(p)].releases
    const release=releases.find(r=>r.bit===1n<<BigInt(v))
    attempts.push([p,release.v])
  }
  if(attempts.length+1!==trace.stats.attempts)throw Error("unexpected virtual packages")
  return {attempts,solution}
}
const [tag,target]=process.argv.slice(2)
if(!(tag in cases))throw Error("unknown tag")
console.log(JSON.stringify(expected(cases[tag],tag,target||null)))
