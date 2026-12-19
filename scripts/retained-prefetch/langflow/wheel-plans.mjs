// SPDX-License-Identifier: MPL-2.0
import {read} from "./simulate.mjs"
import {unpack} from "./pack.mjs"
const cases=unpack({pool:read("pool.jsonl"),index:read("index.json")})
function* plans(cases,table){
  const requiresPython="==3.10.14"
  const distributions=new Map()
  for(const [tag,c] of Object.entries(cases)){
    function requirement([q,mask]){
      const spec=table[q+":"+mask.toString(16)]
      if(spec===undefined)throw Error("missing spelling")
      return c.names[q]+spec
    }
    // Walk only the pinned closure. Unreachable lock entries can have
    // multiple releases and must not constrain the seed.
    const locked=new Map()
    function witness(r){
      for(const [q,mask] of r.deps){
        const pin=c.locked[q]
        if(!(mask & pin.bit))throw Error("invalid locked closure")
        if(!locked.has(c.names[q])){
          locked.set(c.names[q],pin.v)
          witness(pin)
        }
      }
    }
    const root=c.pkgs[0].releases[0]
    witness(root)
    const prefs=Array.from(locked,([p,v])=>p+"=="+v).sort()
    const project=[
      "[project]",'name = "langflow-projection"', 'version = "0"',
      "requires-python = "+JSON.stringify(requiresPython),
      "dependencies = "+JSON.stringify(root.deps.map(requirement),null,2),
      "", "[tool.uv]", "package = false", 'prerelease = "allow"', ""
    ].join("\n")
    const seed=project+"constraint-dependencies = "+JSON.stringify(prefs,null,2)+"\n"
    yield {kind:"project",tag,project,seed,locked:Object.fromEntries(locked)}
    for(let i=1;i<c.names.length;i++){
      const name=c.names[i]
      for(const r of c.pkgs[i].releases){
        const k=name+"@"+r.v
        const metadata=[
          "Metadata-Version: 2.3", "Name: "+name, "Version: "+r.v,
          "Requires-Python: "+requiresPython,
          ...r.deps.map(d=>"Requires-Dist: "+requirement(d)),"",""
        ].join("\n")
        if(distributions.has(k)){
          if(distributions.get(k)!==metadata)throw Error("inconsistent wheel")
        }else{
          distributions.set(k,metadata)
          yield {kind:"wheel",name,version:r.v,metadata,requiresPython}
        }
      }
    }
  }
}
const {table}=JSON.parse(read("specifiers.json"))
for(const row of plans(cases,table))console.log(JSON.stringify(row))
