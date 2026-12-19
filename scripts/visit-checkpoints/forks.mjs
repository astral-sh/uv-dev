// SPDX-License-Identifier: MPL-2.0
import {assert,visitCosts,Fork,Journal,Overflow} from "./history.mjs"

function runTree(roots) {
  const cost=visitCosts(),j=new Journal(),o=new Overflow(),stack=[]
  let scratch=new Map(),selectionHits=0,misses=0,unsuccessfulSearches=0
  function split(parent,last,children) {
    const mark=j.checkpoint(),om=o.checkpoint(),group={parent,last,remaining:children.length}
    for(const node of children)stack.push({group,mark,om,node})
  }
  // The initial pending states hold distinct empty checkpoints.
  for(const root of roots)split(new Fork(cost),new Map(),[root])
  let peakStock=0,peakShared=0,peakJournal=0,materialized=0
  while(stack.length){
    const {group,mark,om,node}=stack.pop()
    const {parent}=group,isLast=--group.remaining===0
    const f=isLast?parent:new Fork(cost,parent),last=isLast?group.last:new Map(group.last)
    j.resume(mark,stack.at(-1)?.mark)
    j.check(f)
    // Stock clones and then clears the selection cache. File pins survive
    // from the split. The combined candidate reuses just a scratch table.
    f.selected=isLast && parent.selected ? parent.selected : new Map(parent.selected)
    f.pins=isLast && parent.pins ? parent.pins : new Set(parent.pins)
    f.selected.clear()
    scratch.clear()
    o.protect(om,stack.at(-1)?.om)
    o.check(f)
    const olast=new Map(last)
    materialized++
    for(const [name,kind,version,outcome="Unforked",mode="registry",range=version,explicit=false] of node.actions){
      const p=f.intern(name,kind)
      if(version===undefined)continue
      if(mode==="registry" && !explicit){
        const hit=table=>table.has(p.id) && table.get(p.id)[0]===range
        assert(hit(f.selected)===hit(scratch),"combined selection hit")
        const pin=p.name+"|"+p.id+"@"+version
        if(hit(scratch)){
          for(const map of [scratch,f.selected])assert(map.get(p.id)[1]===version)
          assert(f.pins.has(pin),"selected version has no file pin")
          selectionHits++
        }else if(version!==null){
          f.selected.set(p.id,[range,version]);scratch.set(p.id,[range,version])
          f.pins.add(pin)
          misses++
        }
      }
      if(version===null){unsuccessfulSearches++;continue}
      const val=j.choose(p,version,outcome,mode,last)
      assert(o.choose(p,version,outcome,mode,olast)===val)
      assert(f.hist.every(h=>h.choose(p,version,outcome,mode)===val),"journal changed batch or reuse")
    }
    j.check(f);o.check(f);f.check()

    const live=new Set([f,...stack.map(r=>r.group.parent)])
    let a=0,b=0;const seen=new Set()
    for(const fork of live){
      for(const set of [...fork.hist[0].rows.values(),...fork.hist[0].tried.values()])a+=set.size
      for(const row of fork.hist[3].rows.values())if(!seen.has(row)){
        seen.add(row);b+=row.map?.size??1
      }
    }
    peakStock=Math.max(peakStock,a)
    peakShared=Math.max(peakShared,b)
    peakJournal=Math.max(peakJournal,j.ps.reduce((n,r)=>n+r.vs.length,0))
    if(node.children?.length)split(f,last,node.children)
    else {
      if(stack.length)o.rewind(stack.at(-1).om)
      f.drop()
    }
  }
  return {materialized,selectionHits,misses,unsuccessfulSearches,peakStock,peakShared,peakJournal,...cost,journal:j.cost,overflow:o.cost}
}

function randomTrees(seed=531998001,trials=750) {
  const r=n=>{seed^=seed<<13;seed^=seed>>>17;seed^=seed<<5;return (seed>>>0)%n}
  const total={materialized:0,choices:0,journalWrites:0,demotions:0,coalesced:0}
  const overflow={journalWrites:0,demotions:0,countsDecremented:0}
  for(let trial=0;trial<trials;trial++) {
    let budget=64
    function node(depth) {
      const actions=Array.from({length:r(40)},()=>[
        "p"+r(6),["proxy","masked"][r(8)]??"base",r(9),
        ["Forked","Unforked","RequiresPython","Unavailable"][r(4)],
        ["initial","url"][r(8)]??"registry"
      ])
      const children=[]
      if(depth<8)for(let left=r(5);left && budget;left--) {
        budget--
        children.push(node(depth+1))
      }
      return {actions,children}
    }
    const x=runTree(Array.from({length:1+r(2)},()=>node(0)))
    for(const k in overflow)overflow[k]+=x.overflow[k]
    total.materialized+=x.materialized
    for(const k in total)if(k!=="materialized")total[k]+=x.journal[k]
  }
  return {trials,total,overflow}
}

function stress(count=100, fanout=16, width=20) {
  const ps=Array.from({length:count},(_,i)=>"p"+i)
  const releases=n=>Array.from({length:n},(_,v)=>v)
  function leaf(child) {
    const actions=[]
    for(const v of releases(width)){
      for(const p of ps)actions.push([p,"base",v,"Unforked"],[p,"base",width+v+child*width,"RequiresPython"])
    }
    return {actions}
  }
  const actions=ps.flatMap(p=>releases(width).map(v=>[p,"base",v,"RequiresPython"]))
  return runTree([{actions,children:Array.from({length:fanout},(_,i)=>leaf(i))}])
}

function splitTrace(t,at,fanout){
  const cut=Math.floor(t.events.filter(e=>e.event==="select").length*at),prefix=[["root","virtual",1,"Unforked","initial"]],suffix=[]
  let n=0
  for(const e of t.events){
    const xs=n<cut?prefix:suffix
    if(e.event==="simple")xs.push([e.p,"base"])
    if(e.event==="select"){xs.push([e.p,"base",e.v,"Unforked","registry",e.mask.toString(16)]);n++}
  }
  if(fanout===1)return runTree([{actions:[...prefix,...suffix]}])
  const children=Array.from({length:fanout},()=>({actions:suffix}))
  return runTree([{actions:prefix,children}])
}
export {runTree,stress,splitTrace,randomTrees}
