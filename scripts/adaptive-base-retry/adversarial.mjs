// SPDX-License-Identifier: MPL-2.0
// Finite-domain model of PubGrub propagation on lazy dependency clauses.
// Bit zero encodes absence. Positive versions are ordered integer labels.
function solve({sizes, dependencies, rank, aliases, preference, available, widened, dynamic=false, pinned}, live, adaptive=false) {
  const bit = v => 1n << BigInt(v)
  const full = p => bit(sizes[p] + 1) - 1n
  const not = (p, mask) => full(p) ^ mask
  const domain = p => trail.findLast(a => a.p === p)?.domain ?? full(p)
  const counts = {attempts:0, distinct:0, baseReads:0, jumps:0, manual:0, aliasClauses:0}
  const priority = new Map(), dirty = new Set()
  const affected = new Set()
  const firstSibling = rank.findIndex(q=>q==="base" || aliases[q]==="base")
  const names=new Map(), ordinal=new Map()
  const name=p=>aliases[p] || p.startsWith("extra") ? "base" : p
  function register(p,singleton) {
    if(!ordinal.has(p)) ordinal.set(p,ordinal.size)
    const n=name(p)
    if(!names.has(n)) names.set(n,{index:names.size,tier:0})
    if(singleton)names.get(n).tier=3
  }
  function updated(p,boost) {
    if(!dynamic) return boost ? firstSibling-0.5 : rank.indexOf(p)
    const {index,tier}=names.get(name(p))
    return (index-tier*(rank.length+1))*(rank.length+1)+(boost ? -1 : ordinal.get(p))
  }
  let lastProxy, retry
  rank = rank.slice()
  const clauses = [], trail = [], visited = new Set(), byDependency = new Map()
  let level = 1

  function assign(p, mask, cause) {
    const narrowed = domain(p) & mask
    if (!narrowed) throw Error("empty assignment")
    dirty.add(p)
    trail.push({p, domain:narrowed, mask, cause, level, index:trail.length})
  }
  function relation(clause, get = domain) {
    const pending = []
    for (const [p, mask] of clause) {
      const d = get(p)
      if (!(d & mask)) return undefined
      if (d & not(p, mask)) pending.push(p)
      if (pending.length > 1) return undefined
    }
    return pending
  }
  function first(p, disjoint) {
    const a = trail.find(a => a.p === p && !(a.domain & disjoint))
    if (!a) throw Error("missing satisfier")
    return a
  }
  function derive(c, p) {
    assign(p, not(p,c.get(p)), c)
  }
  const failures=new Map(), culprits=new Map(), early=[], late=[]
  function inc(map,p) {
    const n=(map.get(p)??0)+1
    map.set(p,n)
    return n
  }
  function record(p,c) {
    if(dynamic!==true) return
    let real=false
    for(const q of c.keys()) if(name(p)!==name(q)) {
      real=true
      if(q!=="root" && inc(culprits,q)===5)late.push(q)
    }
    if(real && inc(failures,p)===5)early.push(next)
  }
  function reprioritize() {
    for(const p of early.splice(0)){
      if(p!=="root")names.get(name(p)).tier=2
    }
    for(const p of late.splice(0)){
      const info=names.get(name(p))
      if(info.tier===1 || info.tier===2)continue
      info.tier=1
      const decision=trail.find(a=>a.p===p && !a.cause)
      if (!decision) continue
      level=decision.level-1
      while(trail.at(-1).level>level)dirty.add(trail.pop().p)
      counts.manual++
    }
  }
  function conflict(c) {
    let learned = false
    while (true) {
      const satisfiers = [...c].map(([p,m]) => first(p,not(p,m)))
      satisfiers.sort((a,b) => b.index - a.index)
      const a = satisfiers[0]
      if (!a || a.level === 1) return undefined
      const {p, mask, cause} = a
      const residual = mask & not(p,c.get(p))
      const prev = Math.max(first(p,residual).level, ...satisfiers.slice(1).map(a=>a.level))
      if (prev < a.level) {
        record(p,c)
        level = prev
        counts.jumps++
        while (trail.at(-1).level > level) dirty.add(trail.pop().p)
        if (learned) clauses.push(c)
        derive(c,p)
        return p
      }
      c = new Map(c)
      for (const [q,m] of cause) {
        const merged = q === p ? c.get(q) | m : (c.get(q) ?? full(q)) & m
        if (merged === full(q)) c.delete(q)
        else c.set(q,merged)
      }
      record(p,c)
      learned = true
    }
  }
  function propagate(initial) {
    const work = [initial]
    while (work.length) {
      const p = work.pop()
      for (let i = clauses.length - 1; i >= 0; i--) {
        const c = clauses[i]
        if (c.retired || !c.has(p)) continue
        const pending = relation(c)
        if (!pending) continue
        if (!pending.length) {
          const q = conflict(c)
          if (q === undefined) return false
          work.splice(0,work.length,q)
          break
        }
        const [q] = pending
        derive(c,q)
        if (!work.includes(q)) work.push(q)
      }
    }
    return true
  }
  function edge(p,m,q,n) {
    const raw = new Map([[p,m],[q,not(q,n)]])
    const key = JSON.stringify([p,q,String(n)])
    const old = byDependency.get(key)
    const active = new Map(raw)
    if (old) {
      old.retired = true
      active.set(p,m | old.get(p))
    }
    clauses.push(active)
    byDependency.set(key,active)
    return raw
  }
  function load(p,v) {
    const deps = dependencies[p]?.[v] ?? []
    if(dynamic) for(const [q,m] of deps) {
      const singleton=pinned?.(p,v,q,m) ?? !(m & (m-1n))
      register(q,singleton)
      if(aliases[q]) register(aliases[q],singleton)
    }
    for (const [q,m] of deps) if (aliases[q]) edge(q,m,aliases[q],m)
    return deps.map(([q,m]) => edge(p,widened?.[p]?.[v] ?? bit(v),q,m))
  }
  function decided() {
    return new Map(trail.filter(a=>!a.cause).map(a=>[a.p,a.domain.toString(2).length-1]))
  }

  let next = "root", steps = 0
  assign("root",bit(1),null)
  load("root",1)
  while (propagate(next)) {
    if (++steps > 100000) throw Error("step limit")
    reprioritize()
    const solution = decided()
    const eligible = rank.filter(p => !solution.has(p) && !(domain(p) & 1n))
    if ((adaptive==="guard" || adaptive==="inert") && retry && (
      aliases[lastProxy]!==retry || (domain(lastProxy)&1n) ||
      (domain(retry)&not(retry,domain(lastProxy)))
    )) retry=undefined
    if (adaptive==="inert" && retry) {
      const relevant=p=>p===retry || aliases[p]===retry
      if (clauses.some(c=>!c.retired && [...c.keys()].some(relevant) &&
          ![...c].some(([q,mask])=>!(domain(q)&mask)))) retry=undefined
    }
    for (const p of eligible) if (dirty.has(p) || !priority.has(p)) {
      priority.set(p,updated(p,retry===p || affected.has(p)))
    }
    dirty.clear()
    retry = undefined
    const p = eligible.sort((a,b)=>priority.get(a)-priority.get(b))[0]
    priority.delete(p)
    if (aliases[p]) lastProxy=p
    if (p === undefined) return {visited, counts, solution}
    next = p
    const base = aliases[p]
    const excluded = live && base && (domain(p) & not(p,domain(base)))
    if (excluded) {
      edge(p,excluded,base,excluded)
      counts.aliasClauses++
      continue
    }
    const candidates = domain(p) & (available?.[p] ?? full(p))
    if (!candidates) {
      clauses.push(new Map([[p,domain(p)]]))
      continue
    }
    const preferred = preference?.[p]
    const v = preferred && (candidates & bit(preferred)) ? preferred : candidates.toString(2).length-1
    counts.attempts++
    const key = JSON.stringify([p,v])
    if (!visited.has(key)) {
      visited.add(key)
      counts.distinct++
      if (p === "base") counts.baseReads++
      const added = load(p,v)
      // After the first backtrack, PubGrub checks for direct conflicts before deciding.
      const direct = (counts.jumps || counts.manual) && added.find(c =>
        relation(c,q=>q===p ? bit(v) : domain(q))?.length === 0
      )
      if (direct) {
        record(p,direct)
        if (adaptive && p === "base") {
          if (adaptive === 'once' || adaptive === 'guard' || adaptive === 'inert') retry=p
          else affected.add(p)
        }
        continue
      }
    }
    level++
    assign(p,bit(v),null)
  }
  return {visited, counts,solution:null}
}

// Graphon requests extras via proxies. Each proxy version depends on the
// same version of both the base and a hidden extra package.
function fixture(masks, {baseFirst, padding=0, blocked="base", extras=5}={}) {
  const sizes = {root:1,graphon:1,tos:1,wrapt:2,base:masks.length}
  const aliases = {}, deps = {}
  const parents = ["graphon","tos"]
  for (let i=0;i<padding;i++) {
    const p = "independent"+i
    sizes[p]=1
    parents.push(p)
  }
  deps.root = {1:parents.map(p=>[p,2n])}
  deps.tos = {1:[["wrapt",2n]]}
  deps.graphon = {1:[]}
  const rank = [...parents,"wrapt"]
  if (baseFirst) rank.push("base")
  const all = (1n << BigInt(masks.length+1))-2n, hidden = []
  for (let i=0;i<extras;i++) {
    const p="proxy"+i, e="extra"+i
    aliases[p]="base"
    sizes[p]=sizes[e]=masks.length
    deps.graphon[1].push([p,all])
    deps[p]={}
    for(let v=1;v<=masks.length;v++) {
      const exact = 1n << BigInt(v)
      deps[p][v]=[["base",exact],[e,exact]]
    }
    rank.push(p)
    if (!i && !baseFirst) rank.push("base")
    hidden.push(e)
  }
  rank.push(...hidden)
  deps[blocked] = Object.fromEntries(masks.map((m,i)=>[i+1,[["wrapt",m]]]))
  return {sizes, dependencies:deps, rank, aliases}
}

function withGaps(f) {
  const names = new Set(Object.keys(f.sizes).filter(p=>/^(base|proxy|extra)/.test(p)))
  const b = v=>1n<<BigInt(v)
  const available={}, widened={}, dependencies={}, sizes={...f.sizes}
  for(const p of names){
    const n=f.sizes[p]
    sizes[p]=2*n+1
    available[p]=0n
    widened[p]={}
    for(let v=2;v<=2*n;v+=2){
      available[p]|=b(v)
      widened[p][v]=b(v-1)|b(v)|b(v+1)
    }
  }
  for(const [p,rows] of Object.entries(f.dependencies)){
    dependencies[p]={}
    for(const [v,edges] of Object.entries(rows)){
      dependencies[p][names.has(p)?2*v:v]=edges.map(([q,mask])=>{
        if(!names.has(q)) return [q,mask]
        if(p==="graphon") return [q,b(sizes[q]+1)-4n]
        if(mask & (mask-1n)) throw Error("expected an exact dependency")
        return [q,mask*mask]
      })
    }
  }
  const preference=Object.fromEntries(Object.entries(f.preference??{}).map(([p,v])=>[p,v&&names.has(p)?2*v:v]))
  return {...f,dependencies,sizes,available,widened,preference}
}
const modes = [
  ["discovery", false,false,false],
  ["retry", false,false,"once"],
  ["retry+domain", false,true,"once"],
  ["inert",false,false,"inert"],
  ["guard",false,false,"guard"],
  ["guard+domain",false,true,"guard"],
  ["adaptive", false,false,true],
  ["domain", false,true,false],
  ["adaptive+domain", false,true,true],
  ["base-first", true,false,false],
  ["base-first+domain", true,true,false],
]
const labels = ["0.21.5","0.22.6","0.22.10","0.22.12","0.22.16","0.22.18","0.22.20","0.22.21","0.22.22","0.22.23","0.22.26","0.22.27","0.22.28","0.22.29","0.22.30","0.22.31","0.22.32","0.23.0","0.23.1","0.24.0","0.24.1","0.25.0","0.25.2","0.27.1","0.27.5"]
const sequence = labels.map((_,i)=>i ? 4n : 2n)

function runMatrix({dynamic=false,gaps=false}={}) {
  const rows = []
  for (const scenario of ["base","extra","compatible","unsatisfiable","mixed"]) {
    for (const [mode,baseFirst,live,adaptive] of modes) {
      let masks = sequence
      if (scenario==="compatible") masks = sequence.map(()=>6n)
      if (scenario==="unsatisfiable") masks = sequence.map(()=>4n)
      const f = fixture(masks,{
        padding:16,baseFirst,blocked:scenario==="extra" ? "extra0" : "base",
      })
      if (scenario==="mixed") {
        f.dependencies.extra0 = f.dependencies.base
        f.dependencies.base = {24:[["wrapt",4n]],25:[["wrapt",4n]]}
      }
      f.dynamic=dynamic; const {counts,solution} = solve(gaps ? withGaps(f) : f,live,adaptive)
      const chosen = solution ? labels[solution.get("base")/(gaps ? 2 : 1)-1] : null
      rows.push({scenario,mode,...counts,chosen})
    }
  }
  return rows
}

function checkOracle() {
  let checks = 0
  const masks = [2n,4n,6n]
  for (let code=0; code<3**6; code++) {
    const get = i => masks[Math.floor(code/3**i)%3]
    const base = [get(0), get(1), get(2)]
    const extra = [get(3), get(4), get(5)]
    const feasible = [1,2,3].filter(v=>(base[v-1]&extra[v-1]&2n)!==0n)
    for (const preferred of [undefined,1,2,3]) {
      const expected = feasible.includes(preferred) ? preferred : feasible.at(-1)
      for (const [mode,baseFirst,live,adaptive] of modes) {
        const f = fixture(base,{baseFirst,extras:2})
        f.dependencies.extra1 = Object.fromEntries(extra.map((m,i)=>[i+1,[["wrapt",m]]]))
        f.preference = Object.fromEntries(["base","proxy0","proxy1"].map(p=>[p,preferred]))
        const {solution} = solve(f,live,adaptive)
        if (solution?.get("base")!==expected) {
          throw Error(JSON.stringify({code,preferred,mode,expected,solution:[...(solution??[])]}))
        }
        for(const [p,v] of solution??[]) for(const [q,mask] of f.dependencies[p]?.[v]??[]) {
          const selected = solution.get(q)??0
          if (!(mask & (1n << BigInt(selected)))) throw Error("invalid solution")
        }
        checks++
      }
    }
  }
  return checks
}

function sweep(adaptive,live=false) {
  const summary={cases:0,better:0,worse:0,attempts:[0,0],minRatio:1,maxRatio:1}
  for(let code=0;code<3**8;code++){
    const get=i=>[2n,4n,6n][Math.floor(code/3**i)%3]
    const base=[0,1,2,3].map(get), extra=[4,5,6,7].map(get)
    const f=fixture(base,{extras:2,padding:2})
    f.dependencies.extra0=Object.fromEntries(extra.map((m,i)=>[i+1,[["wrapt",m]]]))
    const a=solve(f,false), b=solve(f,live,adaptive)
    if (a.solution?.get("base")!==b.solution?.get("base")) throw Error("selection changed")
    const stock=a.counts.attempts,candidate=b.counts.attempts
    summary.attempts[0]+=stock
    summary.attempts[1]+=candidate
    summary.cases++
    const ratio=candidate/stock
    if(ratio>1)summary.worse++
    if(ratio<1)summary.better++
    if(ratio>summary.maxRatio){
      summary.maxRatio=ratio
      summary.worst={code,stock,candidate}
    }
    summary.minRatio=Math.min(summary.minRatio,ratio)
  }
  return summary
}
function makeStress(seed) {
  const roll=n=>{seed=(Math.imul(seed,1664525)+1013904223)>>>0;return Math.floor(n*seed/2**32)}
  const versions = 4, extras=2+roll(2)
  const f=fixture(Array(versions).fill(6n),{extras})
  f.sizes.tos=2
  f.sizes.peer=3
  f.sizes.late=3
  f.dependencies.root[1]=[["graphon",2n],["tos",6n],["peer",14n]]
  const req=(q)=>[q,2n*BigInt(1+roll(2**f.sizes[q]-1))]
  const set=(p,edges)=>{
    f.dependencies[p]=Object.fromEntries(
      Array.from({length:f.sizes[p]},(_,i)=>[i+1,edges()])
    )
  }
  set("tos",()=>[req("wrapt")])
  set("peer",()=>[req("wrapt"),req("late")])
  set("late",()=>[req("wrapt"),req("proxy"+roll(extras))])
  const maybe=q=>roll(3) ? [] : [req(q)]
  set("base",()=>[req("wrapt"),...maybe("peer")])
  for(let i=0;i<extras;i++)set("extra"+i,()=>[...maybe("peer"),...maybe("wrapt"),...maybe("late")])
  const pivot=f.rank.indexOf("proxy0")
  const sameName=f.rank.splice(pivot)
  const order=[...f.rank,"peer","late","target"]
  for(let i=order.length-1;i>0;--i){
    const j=roll(i+1)
    ;[order[i],order[j]]=[order[j],order[i]]
  }
  f.rank=order.flatMap(p=>p==="target"?sameName:[p])
  const v=roll(5)
  f.preference=Object.fromEntries(f.rank.map(p=>[p,sameName.includes(p)?v:roll(f.sizes[p]+1)]))
  return f
}
function stress(n, variant="guard", offset=0,build=makeStress,live=false) {
  let summary={n,better:0,worse:0,different:0,invalid:0,extraBaseRead:0,extraRealRead:0,attempts:[0,0],maxRatio:1}
  for(let i=1+offset;i<=n+offset;i++) {
    const f=build(i), a=solve(f,false), b=solve(f,live,variant)
    const key=s=>s?[...s].sort().toString():"unsat"
    if (key(a.solution)!==key(b.solution)){summary.different++;summary.differentExample??=i}
    if(+!!a.solution!==+!!b.solution)throw Error("satisfiability mismatch at "+i)
    for(const s of [a.solution,b.solution])for(const [p,v] of s??[])for(const [q,m] of f.dependencies[p]?.[v]??[]){
      if(!(m & (1n<<BigInt(s.get(q)??0))))throw Error("invalid at "+i)
    }
    if([...b.visited].some(x=>x.startsWith('["base",') && !a.visited.has(x))){
      summary.extraBaseRead++;summary.readExample??=i
    }
    if([...b.visited].some(x=>!a.visited.has(x) && !/^\["(proxy|extra)/.test(x))){
      summary.extraRealRead++;summary.realExample??=i
    }
    const ratio=b.counts.attempts/a.counts.attempts
    summary.attempts[0]+=a.counts.attempts
    summary.attempts[1]+=b.counts.attempts
    if(ratio>summary.maxRatio){summary.maxRatio=ratio;summary.worst=i}
    if(ratio<1)summary.better++
    if(ratio>1)summary.worse++
  }
  return summary
}
function priorityExample() {
  const f = fixture([6n,6n,4n,6n],{extras:1})
  Object.assign(f.sizes,{aux:2,peer:3,late:3})
  f.rank.push("aux","peer","late")
  f.dependencies.root[1]=[["aux",2n],["peer",14n],["graphon",2n]]
  f.dependencies.peer={
    3:[["aux",4n],["proxy0",16n]],
    2:[["wrapt",2n],["late",10n]],
  }
  f.dependencies.late={
    3:[["wrapt",4n],["proxy0",14n]],
    1:[["proxy0",10n]],
  }
  f.dynamic=true
  f.pinned=(p,v,q)=>["wrapt","graphon"].includes(q)?false:undefined
  return [false,"guard","inert"].map(variant=>{
    const {visited,solution}=solve(f,false,variant)
    return {variant,read:[...visited].map(JSON.parse).filter(([p])=>p==="base").map(([,v])=>v),
            selected:solution?.get("base")}
  })
}

const report = {
  priorityExample:priorityExample(),
  oracleChecks:checkOracle(),
  fixed:runMatrix(),
  dynamic:runMatrix({dynamic:true,gaps:true}),
  sweep:{retry:sweep("once"), guarded:sweep("guard"), combined:sweep("guard",true)},
  stress:{
    fixed:stress(5000),
    dynamicGuard:stress(2500,"guard",0,seed=>({...makeStress(seed),dynamic:true})),
    dynamicInert:stress(2500,"inert",0,seed=>({...makeStress(seed),dynamic:true})),
  }
}
console.log(JSON.stringify(report,null,2))
