// SPDX-License-Identifier: MPL-2.0
import {read, traceCase, replay, stripped} from "./fixtures/simulate.mjs"
import {unpack} from "./fixtures/pack.mjs"

import {readFileSync} from "node:fs"


function splitArms(resolver) {
  const block=resolver.split("                match forked_deps {")[1].split("\n                }\n")[0]
  return [...block.matchAll(/^                    ForkedDependencies::(\w+)([\s\S]*?)(?=^                    ForkedDependencies::|(?![\s\S]))/gm)]
}
function earlierDispatch(resolver) {
  return Object.fromEntries(splitArms(resolver).map(([,name,body])=>[name,
    body.includes(".record_added(")?"added":body.includes(".record_unavailable(")?"tried":"absent"]))
}
function dispatchFromSource(resolver,history){
  if(!resolver.includes(".record(next_id, next_package, &version, &forked_deps);\n                match forked_deps {"))
    throw Error("missing common recording point")
  const cases=splitArms(resolver).map(([,name])=>name)
  const block=history.split("let visit = match outcome {")[1].split("\n        };")[0]
  const dispatch={}
  for(const [,patterns,body] of block.matchAll(/^            (ForkedDependencies::.*?) => \{([\s\S]*?)^            }/gm)){
    const tried=body.includes("Visit::Tried"),added=body.includes("Visit::DependenciesAdded")
    if(tried===added || (tried && !body.includes("if base_name(node).is_none()")))throw Error("unsupported outcome")
    for(const [,name] of patterns.matchAll(/ForkedDependencies::(\w+)/g))dispatch[name]=tried?"tried":"added"
  }
  if(Object.keys(dispatch).length!==cases.length || cases.some(k=>!dispatch[k]))throw Error("unmodeled outcome")
  return dispatch
}

function missingPythonCase(dispatch) {
  const rows=new Set(),batches=[]
  for(let v=7;v>=2;v--){
    if(rows.size===5)batches.push(v)
    const outcome = v===6?"RequiresPython":v===2?"Unforked":"Unavailable"
    if(dispatch[outcome]!=="absent")rows.add(v)
  }
  return batches
}
const rust=path=>readFileSync(new URL("../../"+path,import.meta.url),"utf8")
// Extracted with earlierDispatch from resolver/mod.rs at 5a5f06893571609cca88ef06612140c08d7bb267.
const oldDispatch={"Unavailable":"tried","Unforked":"added","Forked":"added","RequiresPython":"absent"}
const dispatch=dispatchFromSource(rust("crates/uv-resolver/src/resolver/mod.rs"),rust("crates/uv-resolver/src/resolver/visit_history.rs"))
// Simulates only the version histories. All counters are logical operations.
function assert(condition, message="mismatch") {
  if(!condition)throw Error(message)
}
const variants=["stock","joint","inline","shared"]
const columns="choices batchStarts permanentQueries versionClonesOnInsert keysClonedAtFork keysClonedAtWrite innerTablesCreated arcAllocations outerEntriesCloned fastPaths".split(" ")
const zero=()=>Object.fromEntries(columns.map(k=>[k,0]))

class History {
  constructor(variant,cost) {
    Object.assign(this,{variant,cost,rows:new Map(),tried:new Map(),last:new Map()})
  }
  fork(){
    const {variant:v,cost:c}=this
    const dst=new History(v,c)
    dst.last=new Map(this.last)
    for(const [p,row] of this.rows){
      c.outerEntriesCloned++
      if(v==="stock"){
        dst.rows.set(p,new Set(row))
        c.innerTablesCreated++
        c.keysClonedAtFork+=row.size
      }else if(!row.map){
        dst.rows.set(p,{...row})
        c.keysClonedAtFork++
      }else if(v==="shared"){
        row.refs++
        dst.rows.set(p,row)
      }else{
        c.innerTablesCreated++
        c.keysClonedAtFork+=row.map.size
        dst.rows.set(p,{map:new Map(row.map)})
      }
    }
    for(const [p,set] of this.tried){
      c.outerEntriesCloned++
      c.innerTablesCreated++
      c.keysClonedAtFork+=set.size
      dst.tried.set(p,new Set(set))
    }
    return dst
  }
  drop(){
    if(this.variant==="shared")for(const row of this.rows.values())if(row.map)assert(row.refs-->0)
  }
  count({id,name}){
    if(this.variant==="stock")return this.tried.get(name)?.size??0
    const row=this.rows.get(id)
    return row ? row.map?.size??1 : 0
  }
  added({id},version){
    const row=this.rows.get(id)
    if(!row)return false
    if(this.variant==="stock")return row.has(version)
    return row.map ? row.map.get(version)===true : row.added && row.v===version
  }
  choose(pkg, ver, outcome, mode){
    const {id,name,base}=pkg,{cost:c,variant:v}=this,stock=v==="stock"
    c.choices++
    let batch=0
    if(mode==="registry"){
      if(stock)c.permanentQueries++
      if(base){
        const n=this.count(pkg),p=this.last.get(name)??0
        const due=stock
          ? [5,10,20].some(t=>n>=t && p<t) || n>=20 && n-p>=20
          : n>=5 && (p<5 || n>=10 && p<10 || n>=20 && p<20 || n>=20 && n-p>=20)
        if(due){
          this.last.set(name,n)
          batch=Math.min(n,50)
          c.batchStarts++
          if(!stock)c.permanentQueries++
        }
      }
    }
    if(stock && base){
      if(!this.tried.has(name)){
        this.tried.set(name,new Set());c.innerTablesCreated++
      }
      c.versionClonesOnInsert++
      this.tried.get(name).add(ver)
    }
    if(this.added(pkg,ver)){
      c.fastPaths++
      return batch*2+1
    }
    const added=stock
      ? ["Unforked","Forked"].includes(outcome)
      : dispatch[outcome]==="added"
    assert(outcome in dispatch && dispatch[outcome]!=="absent")
    if(stock){
      if(added){
        if(!this.rows.has(id)){
          this.rows.set(id,new Set());c.innerTablesCreated++
        }
        c.versionClonesOnInsert++
        this.rows.get(id).add(ver)
      }
    }else if(base || added){
      let row=this.rows.get(id)
      if(!row && v!=="joint"){
        this.rows.set(id,{v:ver,added})
        c.versionClonesOnInsert++
      }else if(row && !row.map && row.v===ver){
        row.added ||= added
      }else{
        if(!row?.map){
          if(row)c.versionClonesOnInsert++
          row={map:new Map(row?[[row.v,row.added]]:[]),refs:1}
          this.rows.set(id,row)
          c.innerTablesCreated++
          if(v==="shared")c.arcAllocations++
        }
        if(added || !row.map.has(ver)){
          if(v==="shared" && row.refs>1){
            row.refs--
            c.keysClonedAtWrite+=row.map.size
            row={map:new Map(row.map),refs:1}
            this.rows.set(id,row)
            c.innerTablesCreated++
            c.arcAllocations++
          }
          c.versionClonesOnInsert++
          row.map.set(ver,added)
        }
      }
    }
    return batch*2
  }
}

const visitCosts=()=>Object.fromEntries(variants.map(v=>[v,zero()]))
class Fork {
  constructor(cost,parent){
    this.ps=parent?new Map(parent.ps):new Map()
    this.hist=parent ? parent.hist.map(h=>h.fork()) : variants.map(v=>new History(v,cost[v]))
  }
  intern(name,kind="base"){
    name=name.toLowerCase().replace(/[-_.]+/g,"-")
    const k=name+"|"+kind
    if(!this.ps.has(k))this.ps.set(k,{id:this.ps.size,name,base:kind==="base"})
    return this.ps.get(k)
  }
  choose(pkg,v,outcome="Unforked",mode="registry"){
    const [expected,...observed]=this.hist.map(h=>h.choose(pkg,v,outcome,mode))
    assert(observed.every(x=>x===expected),"batch or fast path changed")
    return Math.floor(expected/2)
  }
  check(){
    const [old,...candidates]=this.hist
    for(const pkg of this.ps.values()){
      const added=old.rows.get(pkg.id)??new Set(),tried=old.tried.get(pkg.name)
      for(const h of candidates){
        const row=h.rows.get(pkg.id)
        const pairs=row ? row.map??[[row.v,row.added]] : []
        let positives=0
        for(const [v,a] of pairs){
          assert(added.has(v)===a)
          if(a)positives++
          if(pkg.base)assert(tried.has(v))
        }
        assert(positives===added.size)
        if(pkg.base)assert(old.count(pkg)===h.count(pkg))
      }
    }
  }
  drop(){
    this.check()
    this.hist.forEach(h=>h.drop())
  }
}

function controls(){
  const cost=visitCosts(),f=new Fork(cost),p=f.intern("storage")
  for(let i=0;i<5;i++)assert(f.choose(p,i,i===3?"RequiresPython":"Unavailable")===0)
  // A visit can trigger a batch even if no version's dependencies were added.
  assert(!f.hist[0].rows.size)
  assert(f.choose(p,4,"Unavailable")===5)
  // Rejected candidates must still go through get_dependencies_forking.
  f.choose(p,4)
  assert(cost.stock.fastPaths===0)
  f.choose(p,4)
  assert(cost.stock.fastPaths===1)
  // URL and initial-version choices contribute to counts but start no batches.
  for(let i=5;i<100;i++)assert(!f.choose(p,i,"Unforked",i%2?"url":"initial"))
  assert(f.choose(p,99)===50)
  assert(!f.choose(p,99))
  const extra=f.intern(p.name,"extra")
  for(let i=0;i<20;i++)assert(!f.choose(extra,i))
  const sibling=new Fork(cost,f),a=f.intern("Windows_Only"),b=sibling.intern("Other")
  assert(a.id===b.id && a.name!==b.name)
  for(const [x,id] of [[f,a],[sibling,b]]){
    for(let i=0;i<6;i++)assert(x.choose(id,i)===(i===5?5:0))
    x.drop()
  }
  return cost
}

function randomTest(){
  let seed=746251923
  const roll=n=>{
    seed^=seed<<13;seed^=seed>>>17;seed^=seed<<5
    return (seed>>>0)%n
  }
  const cost=visitCosts()
  let forks=0
  for(let trial=0;trial<1000;trial++){
    const stack=[new Fork(cost)]
    for(let i=0;i<1024;i++){
      const pos=roll(stack.length),state=stack[pos],op=roll(32)
      if(op===0 && stack.length<16){
        stack.push(new Fork(cost,state));forks++
      }else if(op===1 && stack.length>1){
        stack.splice(pos,1)[0].drop()
      }else{
        const kind=["masked","extra","proxy","group"][roll(12)]??"base"
        const p=state.intern("pkg"+roll(6),kind),mode=["url","initial"][roll(10)]??"registry"
        state.choose(p,roll(20),["Unforked","Forked","Unavailable","RequiresPython"][roll(4)],mode)
      }
    }
    stack.forEach(f=>f.drop())
  }
  return {forks,cost}
}
function replayVisits(t,split=-1,children=1){
  const selections=t.events.filter(e=>e.event==="select")
  const cost=visitCosts(),base=new Fork(cost),linear=children===1,observed=[]
  base.choose(base.intern("root","virtual"),1,"Unforked","initial")
  const walk=(state,start,end)=>{
    for(let i=start;i<end;i++){
      const e=selections[i]
      if(state.choose(state.intern(e.p),e.v) && linear)observed.push(e.p)
    }
  }
  if(linear){
    walk(base,0,selections.length)
    base.drop()
    const expected=replay(stripped(t),"stock").batches
    assert(String(observed)===String(expected),"independent trigger mismatch")
  }else{
    const cut=Math.floor(selections.length*split)
    walk(base,0,cut)
    const branches=Array.from({length:children-1},()=>new Fork(cost,base))
    for(const f of [base,...branches]){
      walk(f,cut,selections.length)
      f.drop()
    }
  }
  return cost
}
function evaluateVisits(cases,workloads){
  const totals=[visitCosts(),visitCosts()],rows=[]
  for(const {tag,upgrade} of workloads){
    const runs=[false,true].map((retain,i)=>{
      const t=traceCase(cases[tag],tag,upgrade,retain),r=replayVisits(t)
      assert(r.stock.choices===t.stats.attempts,"missing root")
      for(const v of variants)for(const k of columns)totals[i][v][k]+=r[v][k]
      return variants.map(v=>columns.map(k=>r[v][k]))
    })
    rows.push([tag,upgrade,...runs])
  }
  const trace=traceCase(cases["v0.6.5"],"v0.6.5",null,false)
  const sensitivity=[0,0.25,0.5,0.75,1].flatMap(split=>
    [2,4,16].map(children=>({split,children,cost:replayVisits(trace,split,children)})))
  const negative=missingPythonCase(oldDispatch),corrected=missingPythonCase(dispatch)
  assert(!negative.length && String(corrected)==="2","Python regression")
  return {negative,corrected,dispatch,oldDispatch,columns,variants,controls:controls(),random:randomTest(),totals,rows,sensitivity}
}

const cases=unpack({pool:read("pool.jsonl"),index:read("index.json")})
const inputs=JSON.parse(read("runs.json")).rows
console.log(JSON.stringify(evaluateVisits(cases,inputs)))
