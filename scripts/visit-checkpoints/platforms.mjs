// SPDX-License-Identifier: MPL-2.0
import {pack,unpack} from "./platform-fixture/pack.mjs"
import {assert} from "./history.mjs"

function validationOf(c) {
  const visited=new Set()
  function visit(i) {
    if(visited.has(i))return
    visited.add(i)
    const r=i?c.locked[i]:c.pkgs[0].releases[0]
    for(const [q,mask] of r.deps){
      if(!(mask & c.locked[q].bit))throw Error("invalid locked platform")
      visit(q)
    }
  }
  visit(0)
  return Object.fromEntries(Array.from(visited,i=>[c.names[i],i?c.locked[i].v:c.pkgs[0].releases[0].v]))
}
function packPlatforms(inputs) {
  const cases={},sorted=x=>JSON.stringify(Object.entries(x).sort())
  for(const [i,data] of inputs.entries())for(const [tag,c] of Object.entries(data.cases)){
    if(sorted(validationOf(c))!==sorted(data.validation[tag]))throw Error("closure mismatch")
    cases[i+"/"+tag]=c
  }
  return pack(cases)
}
function loadPlatforms(packed) {
  const inputs=[]
  for(const [key,c] of Object.entries(unpack(packed))){
    const [i,tag]=key.split("/"),data=inputs[i]??={cases:{},validation:{}}
    data.cases[tag]=c
    data.validation[tag]=validationOf(c)
  }
  return inputs
}
// Split the environments as soon as their answers differ. A query returns
// a candidate (or none), followed separately by its lowered dependencies.
// The candidate counts as tried before splitting for dependency markers.
function environmentTraces(solve,inputs,tag,upgrade,inherit=false){
  const parsed=p=>[p.split("[")[0],p.includes("[")?p:p==="$root"?"virtual":"base"]
  const otherPrefs=new Map()
  function addPrefs(solution,fromLock){
    for(const [p,v] of Object.entries(solution)){
      if(p.includes("[") || p==="$root" || fromLock && p===upgrade)continue
      if(!otherPrefs.has(p))otherPrefs.set(p,new Set())
      otherPrefs.get(p).add(v)
    }
  }
  if(inherit && upgrade!==null)for(const data of inputs)addPrefs(data.validation[tag],true)
  return inputs.map(({cases,validation})=>{
    const c=cases[tag],events=[]
    const add=(key,actions=[])=>events.push([JSON.stringify(key,(_,v)=>typeof v==="bigint"?String(v):v),actions])
    const preferences=!inherit ? undefined : (i,available)=>{
      const p=parsed(c.names[i])[0]
      // Matching lock preferences first. Other partitions are disjoint
      // from this one, so all remaining preferences are highest-first.
      const own=upgrade!==null && p!==upgrade ? validation[tag][p] : undefined
      const rs=c.pkgs[i].releases
      return rs.find(r=>r.v===own && available(r))
          ?? rs.find(r=>otherPrefs.get(p)?.has(r.v) && available(r))
    }
    const {stats,solution}=solve(c,{upgrade,preferences,log([kind,i,reply,range]){
      if(kind!=="query")return
      const p=c.names[i],node=parsed(p)
      if(!reply)return add(["none",i,range],[[...node,null,"no-candidate","registry",range]])
      const [bit,gap,deps]=reply,release=c.pkgs[i].releases.find(r=>r.bit===bit)
      add(["select",i,bit,range],[[...node,release.v,"Unforked",i?"registry":"initial",range]])
      if(deps)add(["dependencies",i,gap,deps],deps.map(([q])=>parsed(c.names[q])))
    }})
    add(["done"])
    const sort=x=>JSON.stringify(Object.entries(x).sort())
    if(!solution || upgrade==="keep" && sort(solution)!==sort(validation[tag]))throw Error("selection")
    if(inherit)addPrefs(solution,false)
    return {events,attempts:stats.attempts,jumps:stats.jumps}
  })
}
function commonTree(traces){
  const root={actions:[],edges:new Map()}
  for(const {events} of traces){
    let node=root
    for(const [key,actions] of events){
      if(!node.edges.has(key))node.edges.set(key,{actions,edges:new Map()})
      node=node.edges.get(key)
      if(JSON.stringify(node.actions)!==JSON.stringify(actions))throw Error("unshared event")
    }
  }
  function collapse(node){
    const actions=node.actions.slice()
    while(node.edges.size===1){
      node=node.edges.values().next().value
      actions.push(...node.actions)
    }
    return {actions,children:Array.from(node.edges.values(),collapse)}
  }
  return collapse(root)
}


const eventKey=x=>JSON.stringify(x,(_,v)=>typeof v==="bigint"?String(v):v)
const parseNode=p=>[p.split("[")[0],p.includes("[")?p:p==="$root"?"virtual":"base"]

function adaptiveTree(solve,inputs,tag,upgrade,{inherit=true,initial=false}={}){
  const pools=new Map(),solutions=[]
  function add(points,locks){
    if(!inherit)return
    for(const [p,v] of Object.entries(points)){
      if(p.includes("[") || p==="$root" || locks && p===upgrade)continue
      if(!pools.has(p))pools.set(p,new Set())
      pools.get(p).add(v)
    }
  }
  if(upgrade!==null)for(const d of inputs)add(d.validation[tag],true)

  function extend(index,prefix){
    const {cases,validation}=inputs[index],c=cases[tag],events=[]
    const fixed=prefix.map(([str])=>JSON.parse(str)).filter(([k])=>k==="select" || k==="none")
    function emit(key,actions=[]){
      const str=eventKey(key)
      if(events.length<prefix.length)assert(prefix[events.length][0]===str,"prefix not reproduced")
      events.push([str,actions])
    }
    let n=0
    const preferences=(i,available)=>{
      const prior=fixed[n++],name=c.names[i],p=parseNode(name)[0],rs=c.pkgs[i].releases
      if(prior){
        assert(i===prior[1],"different next package")
        if(prior[0]==="none"){
          assert(!rs.some(available),"expected empty range")
          return
        }
        const chosen=rs.find(r=>r.bit===BigInt(prior[2]))
        assert(chosen && available(chosen),"no longer common choice")
        return chosen
      }
      if(!inherit)return upgrade!==null && p!==upgrade ? c.locked[i] : undefined
      const current=upgrade!==null && p!==upgrade ? validation[tag][p] : undefined
      return rs.find(r=>r.v===current && available(r))
          ?? rs.find(r=>pools.get(p)?.has(r.v) && available(r))
    }
    const {solution,stats}=solve(c,{upgrade,preferences,log([kind,i,reply,range]){
      if(kind!=="query")return
      const node=parseNode(c.names[i])
      if(!reply)return emit(["none",i,range],[[...node,null,"no-candidate","registry",range]])
      const [bit,gap,deps]=reply,r=c.pkgs[i].releases.find(x=>x.bit===bit)
      emit(["select",i,bit,range],[[...node,r.v,"Unforked",i?"registry":"initial",range]])
      if(deps)emit(["dependencies",i,gap,deps],deps.map(([q])=>parseNode(c.names[q])))
    }})
    emit(["done"])
    const ordered=obj=>eventKey(Object.entries(obj).sort())
    assert(solution && events.length>=prefix.length)
    if(upgrade==="keep")assert(ordered(solution)===ordered(validation[tag]))
    return {solution,stats,events}
  }

  function walk(region,prefix=[]){
    const replies=region.map(i=>extend(i,prefix))
    const first=replies[0].events
    let cut=prefix.length
    while(cut<first.length && replies.every(r=>r.events[cut]?.[0]===first[cut][0]))cut++
    const actions=first.slice(prefix.length,cut).flatMap(([,a])=>a)
    if(cut===first.length){
      assert(replies.every(r=>r.events.length===cut),"missing terminal event")
      for(const [j,i] of region.entries())solutions[i]={solution:replies[j].solution,stats:replies[j].stats}
      add(replies[0].solution,false)
      return {actions,children:[]}
    }
    // As in uv, push siblings onto a LIFO queue. After a solved leaf,
    // newly added preferences apply only to the unexecuted suffix.
    const groups=new Map()
    replies.forEach((r,j)=>{
      const key=r.events[cut][0]
      if(!groups.has(key))groups.set(key,[])
      groups.get(key).push(region[j])
    })
    assert(groups.size>1,"empty split")
    const next=first.slice(0,cut)
    const children=Array.from(groups.values()).reverse().map(g=>walk(g,next)).reverse()
    return {actions,children}
  }

  const indices=inputs.map((_,i)=>i)
  const roots=initial
    ? indices.toReversed().map(i=>walk([i])).reverse()
    : [walk(indices)]
  return {roots,solutions}
}
export {packPlatforms,loadPlatforms,environmentTraces,commonTree,adaptiveTree}
