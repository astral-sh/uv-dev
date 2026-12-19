// SPDX-License-Identifier: MPL-2.0
import {assert} from "./history.mjs"

// Capacity models an open-addressed table with at least one free bucket,
// growing by powers of two. Header/control byte scans are an upper bound.
function selectionTrial(roots,mode) {
  const stats={choices:0,hits:0,clones:0,keysCloned:0,capacityCloned:0,
    clearedSlots:0,growths:0,rehashKeys:0,peakCapacity:0,peakKeys:0}
  let spare
  const stack=[],table=()=>({entries:new Map(),slots:0})
  function push(nodes,cache){
    const group={left:nodes.length,cache}
    for(const node of nodes)stack.push({group,node})
  }
  const capacity=x=>x>4?x-x/8:Math.max(0,x-1)
  function clear(t){
    if(t.entries.size)stats.clearedSlots+=t.slots
    t.entries.clear()
    return t
  }
  function set(t,k,v){
    if(!t.entries.has(k) && t.entries.size>=capacity(t.slots)){
      stats.rehashKeys+=t.entries.size;stats.growths++
      t.slots=t.slots?2*t.slots:4
    }
    t.entries.set(k,v)
  }
  function peak(t){
    const tables=new Set([t,...stack.map(x=>x.group.cache).filter(Boolean)])
    let keys=0,capacity=0
    for(const t of tables){keys+=t.entries.size;capacity+=t.slots}
    stats.peakKeys=Math.max(stats.peakKeys,keys)
    stats.peakCapacity=Math.max(stats.peakCapacity,capacity)
  }
  for(const node of roots)push([node],null)
  while(stack.length){
    const {group,node}=stack.pop(),previous=group.cache
    group.left--
    let t
    if(previous){
      if(group.left){
        stats.clones+=+(previous.slots>0)
        stats.keysCloned+=previous.entries.size
        stats.capacityCloned+=previous.slots
        t={slots:previous.slots,entries:new Map(previous.entries)}
        peak(t)
      }else t=previous
      clear(t)
    }else t=spare??table()
    for(const [p,kind,v,outcome,path="registry",range=v,explicit=false] of node.actions){
      if(v===undefined || path!=="registry" || explicit)continue
      stats.choices++
      const k=p+"|"+kind
      if(t.entries.has(k) && t.entries.get(k)[0]===range){
        assert(t.entries.get(k)[1]===v,"stale selection")
        stats.hits++
      }else if(v!==null)set(t,k,[range,v])
    }
    peak(t)
    if(node.children?.length)push(node.children,mode==="stock"?t:null)
    if(stack.length && mode!=="stock" && mode!=="fresh"){
      spare=mode==="unsafe"?t:mode==="bounded" && capacity(t.slots)>4*t.entries.size?undefined:clear(t)
    }
  }
  return stats
}
const policies=["stock","fresh","reuse","bounded"]
function comparePolicies(roots){
 const [base,...others]=policies.map(mode=>selectionTrial(roots,mode))
 for(const r of others)assert(r.choices===base.choices && r.hits===base.hits)
 return [base,...others]
}
function seesStale(roots){
 try{selectionTrial(roots,"unsafe");return false}
 catch(e){if(e.message==="stale selection")return true;throw e}
}
function testLocal(){
 const a=(p,v,range,explicit=false)=>[p,"base",v,"Unforked","registry",range,explicit]
 const parent=a("reader",2,"any"),child=a("reader",1,"any")
 const regression=[{actions:[parent,a("reader",3,"any",true),parent],children:[
   {actions:[child,child]}, {actions:[parent,parent]}]}]
 assert(seesStale(regression),"stale-cache mutant survived")
 const wide=Array.from({length:2048},(_,i)=>a("pkg"+i,1,"any"))
 const broom=[{actions:wide},...Array.from({length:128},()=>({actions:wide.slice(0,2)}))].reverse()
 return {policies,regression:comparePolicies(regression),broom:comparePolicies(broom)}
}

export {comparePolicies,policies,testLocal}
