// SPDX-License-Identifier: MPL-2.0
import {readFileSync} from "node:fs"
import {loadPlatforms} from "./platforms.mjs"
import reference from "./platform-fixture/reference.cjs"
import {dynamicTotals,dynamicRows,orderStudy} from "./markers.mjs"
import {depthStudy} from "./enriched.mjs"
import {testLocal} from "./selections.mjs"
import {unpack} from "./fixtures/pack.mjs"
import {read} from "./fixtures/simulate.mjs"

function study(mode) {
 const fixture=read=>({pool:read("pool.jsonl"),index:read("index.json")})
 if(mode==="enriched")return depthStudy(unpack(fixture(read)),JSON.parse(read("runs.json")).rows)

 const data=fixture(name=>readFileSync(new URL("platform-fixture/"+name,import.meta.url),"utf8"))
 const inputs=loadPlatforms(data)
 if(mode==="markers"){
   const keys=[],rows=Array.from(dynamicRows(inputs,keys))
   return {keys,rows,totals:dynamicTotals(keys,rows),controls:testLocal()}
 }
 if(mode==="orders")return ["v0.6.5","v1.0.16"].flatMap(tag=>
   [null,"numpy","aiohttp","unstructured","yarl","keep"]
     .map(upgrade=>orderStudy(reference.solve,inputs,tag,upgrade)))
 throw Error("choose enriched, markers or orders")
}
console.log(JSON.stringify(study(process.argv[2])))

