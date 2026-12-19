// SPDX-License-Identifier: MPL-2.0
import reference from "./platform-fixture/reference.cjs"
import {adaptiveTree,environmentTraces,commonTree} from "./platforms.mjs"
import {comparePolicies,policies} from "./selections.mjs"
import {assert} from "./history.mjs"
import {runTree} from "./forks.mjs"
const {solve:markerSolve}=reference

function dynamicRow(inputs,tag,upgrade,reverse,initial,keys){
  const order=reverse?inputs.toReversed():inputs
  function test(tree) {
    const costs=runTree(tree.roots),cache=comparePolicies(tree.roots)
    assert(costs.selectionHits===cache[0].hits,"interaction mismatch")
    const fields={
      ...costs,
      maxLeafAttempts:Math.max(...tree.solutions.map(s=>s.stats.attempts)),
      maxLeafJumps:Math.max(...tree.solutions.map(s=>s.stats.jumps))
    }
    for(const [i,name] of policies.entries())fields[name+"Selections"]=cache[i]
    const flat=Object.entries(fields).flatMap(([k,v])=>typeof v==="number"?
      [[k,v]]:Object.entries(v).map(([s,x])=>[k+"."+s,x]))
    if(!keys.length)keys.push(...flat.map(([k])=>k))
    assert(String(keys)===String(flat.map(([k])=>k)))
    return flat.map(([,v])=>v)
  }
  const bare=adaptiveTree(markerSolve,order,tag,upgrade,{initial,inherit:false})
  const traces=environmentTraces(markerSolve,order,tag,upgrade)
  const independent=initial
    ? traces.map(t=>({actions:t.events.flatMap(([,a])=>a),children:[]}))
    : [commonTree(traces)]
  assert(JSON.stringify(bare.roots)===JSON.stringify(independent),"dynamic split diverged from static no-pref control")
  const withPrefs=adaptiveTree(markerSolve,order,tag,upgrade,{initial})
  const changed=bare.solutions.map(({solution},i)=>{
    const next=withPrefs.solutions[i].solution
    return Object.keys({...solution,...next}).filter(k=>solution[k]!==next[k])
      .sort().map(k=>[k,solution[k]??null,next[k]??null])
  })
  return [tag,upgrade,+reverse,+initial,test(bare),test(withPrefs),changed]
}

const markerUpgrades=[null,"keep","unstructured","yarl","aiohttp","numpy"]

function* dynamicRows(inputs,keys){
  for(const tag of Object.keys(inputs[0].cases))for(const upgrade of markerUpgrades)
    for(const reverse of [false,true])for(const initial of [false,true])
      yield dynamicRow(inputs,tag,upgrade,reverse,initial,keys)
}
function unpackRow(keys,vs){
  const o={}
  for(const [i,k] of keys.entries()) {
    const [g,field]=k.split(".")
    if(field)(o[g]??={})[field]=vs[i]
    else o[g]=vs[i]
  }
  return o
}
function dynamicTotals(keys,rows){
  return [false,true].flatMap(reverse=>[false,true].map(initial=>{
    const rs=rows.filter(r=>r[2]===+reverse && r[3]===+initial)
    const read=(col,max=false)=>unpackRow(keys,keys.map((_,i)=>
      rs.reduce((a,r)=>max?Math.max(a,r[col][i]):a+r[col][i],0)))
    return {reverse,initial,n:rs.length,inputsChangingUnderPrefs:rs.filter(r=>r[6].some(a=>a.length)).length,
      sumWithoutPrefs:read(4),sumWithPrefs:read(5),maxWithPrefs:read(5,true)}
  }))
}
function orderStudy(solve,inputs,tag,upgrade){
 const pairs=new Map()
 const id=(p,v)=>{const k=p.split("[")[0]+"@"+v
   if(!pairs.has(k))pairs.set(k,1n<<BigInt(pairs.size));return pairs.get(k)}
 const asBits=(solution,lock)=>Object.entries(solution).reduce((b,[p,v])=>
   p==="$root" || p.includes("[") || lock && p===upgrade ? b : b|id(p,v),0n)
 const warmStart=upgrade===null?0n:inputs.reduce((b,d)=>b|asBits(d.validation[tag],true),0n)
 const memo=new Map(),branches=new Map()
 function branch(i,pools) {
   const key=i+"/"+pools.toString(16)
   if(branches.has(key))return branches.get(key)
   const c=inputs[i].cases[tag],pins=inputs[i].validation[tag]
   function preferences(q,available){
     const p=c.names[q].split("[")[0],rs=c.pkgs[q].releases
     const pin=upgrade!==null && p!==upgrade ? rs.find(r=>r.v===pins[p] && available(r)):null
     return pin??rs.find(r=>available(r) && (pools&id(p,r.v)))
   }
   let demanded=0n
   const {solution,stats}=solve(c,{upgrade,preferences,log([k,p,v]){
     if(k==="try" && p!=="$root")demanded|=id(p,v)
   }})
   assert(solution && demanded)
   const value={demanded,added:asBits(solution,false),attempts:stats.attempts,jumps:stats.jumps,
     clauses:stats.clauseVisits,solution}
   branches.set(key,value)
   return value
 }
 const metrics=["attempts","jumps","clauses","pairs"]
 const pop=b=>Array.from(b.toString(16),d=>"0112122312232334"[parseInt(d,16)]).reduce((n,s)=>n+(+s),0)
 function dp(mask,pools,seen) {
   const k=[mask,pools.toString(16),seen.toString(16)].join("/")
   if(memo.has(k))return memo.get(k)
   const best=Object.fromEntries(metrics.map(p=>[p,[null,null]]))
   if(!mask){
     for(const p of metrics)best[p].fill([p==="pairs"?pop(seen):0,[]])
   }else for(let i=0;i<inputs.length;i++)if(mask&1<<i){
     const b=branch(i,pools),suffix=dp(mask^(1<<i),pools|b.added,seen|b.demanded)
     for(const p of metrics)for(const j of [0,1]){
       const [n,order]=suffix[p][j],x=n+(b[p]??0),prev=best[p][j]
       if(!prev || (j?x>prev[0]:x<prev[0]))best[p][j]=[x,[i,...order]]
     }
   }
   memo.set(k,best);return best
 }
 const range=dp((1<<inputs.length)-1,warmStart,0n)
 function replay(order){
   const solutions=[]
   let pool=warmStart,bits=0n
   const r={attempts:0,jumps:0,clauses:0,pairs:0}
   for(const i of order){
     const b=branch(i,pool)
     pool|=b.added;bits|=b.demanded
     for(const k in r)r[k]+=b[k]??0
     solutions[i]=b.solution
   }
   return {...r,pairs:pop(bits),solutions}
 }
 const baseline=replay(inputs.map((_,i)=>i).reverse())
 function describe(base){const {solutions,...metrics}=base
   const different=solutions.map((s,i)=>Object.keys({...s,...baseline.solutions[i]})
     .filter(p=>s[p]!==baseline.solutions[i][p]).length)
   return {...metrics,different}
 }
 const measures=Object.fromEntries(metrics.map(p=>[p,range[p].map(([n,order])=>{
   const result=replay(order);assert(n===result[p],"bad witness")
   return {order,...describe(result)}
 })]))
 return {tag,upgrade,baseline:describe(baseline),measures,states:memo.size,subsolves:branches.size}
}
export {dynamicRows,dynamicTotals,orderStudy}
