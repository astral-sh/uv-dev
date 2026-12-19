// SPDX-License-Identifier: MPL-2.0
import {readFileSync} from "node:fs"
import {execFileSync} from "node:child_process"
import {createHash} from "node:crypto"
import corpus from "./platform-fixture/langflow.cjs"
import {packPlatforms,loadPlatforms} from "./platforms.mjs"

const root=process.argv[2]
if(!root)throw Error("provide path to Langflow Git checkout")
const read=file=>readFileSync(new URL("./platform-fixture/"+file,import.meta.url),"utf8")
function blob(sha){
 const data=execFileSync("git",["-C",root,"cat-file","blob",sha],{maxBuffer:20*1024**2})
 const actual=createHash("sha1").update("blob "+data.length+"\0").update(data).digest("hex")
 if(actual!==sha)throw Error("wrong input blob")
 return data.toString()
}
const source=await corpus.aligned(blob)
const {pool,index}=packPlatforms(source)
const restored=loadPlatforms({pool,index})
function contents(c){
 return JSON.stringify({
   names:c.names,locked:c.locked.map(x=>x?.v),
   packages:c.pkgs.map(({full,releases})=>[full,releases.map(({v,bit,gap,deps})=>[v,bit,gap,deps])])
 },(_,x)=>typeof x==="bigint"?String(x):x)
}
source.forEach(({cases},i)=>{
 for(const [tag,c] of Object.entries(cases)){
   if(contents(c)!==contents(restored[i].cases[tag]))throw Error("lossy fixture")
 }
})
if(pool!==read("pool.jsonl") || index!==read("index.json"))throw Error("mismatched fixture")
console.log("All source and fixture bytes match.")
