// SPDX-License-Identifier: MPL-2.0
// Finite-domain model of PubGrub propagation on lazy dependency clauses.
// Bit zero encodes absence. Positive versions are ordered integer labels.
function solve({sizes, dependencies, rank, aliases, preference, available, widened, dynamic=false, pinned, emit, families}, live, adaptive=false) {
  const bit = v => 1n << BigInt(v)
  const full = p => bit(sizes[p] + 1) - 1n
  const not = (p, mask) => full(p) ^ mask
  const domain = p => trail.findLast(a => a.p === p)?.domain ?? full(p)
  const counts = {attempts:0, distinct:0, baseReads:0, jumps:0, manual:0, aliasClauses:0}
  const priority = new Map(), dirty = new Set()
  const affected = new Set()
  const firstSibling = rank.findIndex(q=>q==="base" || aliases[q]==="base")
  const names=new Map(), ordinal=new Map()
  const name=p=>families?.[p] ?? aliases[p] ?? (p.startsWith("extra") ? "base" : p)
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
  let shallowest = Infinity
  let level = 1

  let order = []
  const previsited = new Map()
  function rewind() {
    while(trail.at(-1).level > level)dirty.add(trail.pop().p)
    const live = new Set(trail.map(a=>a.p))
    order = order.filter(p=>live.has(p))
  }
  function assign(p, mask, cause) {
    let index = order.indexOf(p)
    if(index===-1)index = order.push(p)-1
    if(!cause)[order[level-1],order[index]]=[order[index],order[level-1]]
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
      shallowest=Math.min(shallowest,level)
      rewind()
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
        shallowest=Math.min(shallowest,level)
        counts.jumps++
        rewind()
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
    if(emit) for(const p of order.slice(level)) {
      const assignment=trail.findLast(a=>a.p===p)
      if(assignment.level===level && !(assignment.domain & 1n) && previsited.get(p)!==assignment.domain) {
        previsited.set(p,assignment.domain)
        emit({event:'visit',p,mask:assignment.domain})
      }
    }
    reprioritize()
    emit?.({event:'prefix',level:shallowest})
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
    if(emit) {
      const termAt=k=>trail.findLast(a=>a.p===p && a.cause && a.level<=k)?.domain
      emit({
        event:"select",p,v,mask:domain(p),
        permanent:termAt(1),
        observed:Number.isFinite(shallowest)?termAt(shallowest):undefined,
      })
    }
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
const bit=v=>1n<<BigInt(v)
const full=n=>bit(n+1)-1n
const highest=m=>m ? m.toString(2).length-1 : 0
const lowest=m=>highest(m & -m)

// undefined means no extra stopping condition. Only positive, non-singleton
// domains may truncate the ordered fallback.
function bounds(mask) {
  if(mask===undefined || (mask&1n) || !(mask & (mask-1n)))return undefined
  return [lowest(mask),highest(mask)]
}

function reached(version, cursor, ascending) {
  return ascending ? version>=cursor : version<=cursor
}

// The transition from Compatible to InOrder spends one unit of the
// stock iteration budget, including when no request is issued.
function plan({v,mask,permanent,observed,select,ascending,limit,
               mode="stock",start,eligible=()=>true,abort=()=>false}) {
  let bound=mode==="stock" ? undefined : bounds(observed)
  let compatible=start===undefined, previous=start??v
  const sent=[]
  for(let i=0;i<limit;i++){
    let range=compatible ? mask : ascending ? ~(bit(previous+1)-1n) : bit(previous)-1n
    if(!compatible && permanent!==undefined) range &= permanent
    const next=select(range)
    if(!next){
      if(!compatible) break
      compatible=false
      continue
    }
    if(!compatible && bound && (next<bound[0] || next>bound[1])) {
      if(mode==="trim") break
      if(!reached(v,previous,ascending)) {
        return {sent,tail:{start:previous,limit:limit-i}}
      }
      bound=undefined
    }
    previous=next
    mask &= ~bit(next)
    if(abort(next)) break
    if(eligible(next)) sent.push(next)
  }
  return {sent}
}

// Virtual network for a single successful solve. All time is modeled in ms.
// At most k requests can overlap their RTT. Bodies share one FIFO link.
// Requests that have already been enqueued share their completion time.
function network({slots=8,latency=20,rate=2048,primed=new Set(),revalidate=true,shared=true}={}) {
  const free=Array(slots).fill(0), ready=new Map()
  let now=0,link=0,bytes=0,requests=0
  function queue(key, size=16384) {
    if(ready.has(key))return
    if(primed.has(key)){
      if(!revalidate){
        ready.set(key,now)
        return
      }
      size=256
    }
    const i=free.indexOf(Math.min(...free))
    const start=Math.max(free[i],now)
    const end=Math.max(start+latency,shared ? link : 0)+size/rate
    free[i]=end
    link=Math.max(link,end)
    ready.set(key,end)
    bytes+=size
    requests++
  }
  function wait(key) {
    now=Math.max(now,ready.get(key))
    if(!Number.isFinite(now))throw Error("wait on an unscheduled request")
  }
  return {
    queue,wait,
    keys:()=>new Set(ready.keys()),
    result:()=>({modeledDemandMs:now,modeledDrainedMs:Math.max(now,link),requests,bytes}),
  }
}

function capture(f) {
  const events=[]
  const result=solve({...f,dynamic:true,emit:e=>events.push(e)})
  return {events,f,result}
}

function replay({events,f},mode,options) {
  const net=network(options)
  const tried=new Map(), last=new Map(), pending=new Map(), actions=[]
  const demanded=new Set()
  for(const e of events) {
    if(e.event==="prefix" || f.aliases[e.p])continue
    const p=f.families?.[e.p] ?? (e.p.startsWith("extra")?"base":e.p)
    const key=v=>p+"@"+v
    const select=r=>highest(r & (f.available?.[p] ?? full(f.sizes[p])) & ~1n)
    const send=versions=>{for(const v of versions)net.queue(key(v))}
    if(e.event==="visit"){
      if(p!==e.p)continue
      const preference=f.preference?.[p]
      const v=preference && (e.mask & bit(preference)) ? preference : select(e.mask)
      if(v)net.queue(key(v))
      continue
    }
    net.queue(key(e.v))
    demanded.add(key(e.v))
    if(p===e.p) {
      const tail=pending.get(p)
      if(tail && reached(e.v,tail.start,tail.ascending)){
        const {sent,tail:again}=plan(tail)
        if(again)throw Error("a resumed batch must finish")
        send(sent)
        pending.delete(p)
        actions.push({event:"resume",p,cursor:tail.start,sent})
      }
      const history=tried.get(p)??new Set()
      const n=history.size, previous=last.get(p)??0
      if([5,10,20].some(k=>n>=k && previous<k) || (n>=20 && n-previous>=20)) {
        const frozen={...e,select,limit:Math.min(n,50)}
        const {sent,tail}=plan({...frozen,mode:pending.has(p)?"stock":mode})
        send(sent)
        if(tail) {
          actions.push({event:"suspend",p,cursor:tail.start,sent})
          pending.set(p,Object.freeze({...frozen,...tail}))
        }
        last.set(p,n)
      }
      history.add(e.v)
      tried.set(p,history)
    }
    net.wait(key(e.v))
  }
  return {...net.result(),unconsumed:net.keys().size-demanded.size,actions,keys:net.keys()}
}

function transitive({siblings=5,rejected=24,excluded=20,lowerEligible=3,padding=0}={}) {
  const locked=excluded+lowerEligible+1
  const masks=Array(locked).fill(2n).concat(Array(rejected).fill(4n))
  const f=withGaps(fixture(masks,{padding,extras:Math.max(1,siblings)}))
  const required=full(f.sizes.base)&~(bit(2*(excluded+1))-1n)
  if(siblings) {
    for(const dep of f.dependencies.graphon[1])dep[1]=required
  } else {
    f.dependencies.graphon[1]=[["base",required]]
  }
  return f
}

function paired(n=25) {
  const sizes={root:1,parent:n,child:n,shared:2}
  const rank=["shared","parent","child"]
  const dependencies={
    root:{1:[["shared",2n],["parent",full(n)&~1n]]},parent:{},child:{},
  }
  for(let v=1;v<=n;v++) {
    dependencies.parent[v]=[["child",bit(v)]]
    dependencies.child[v]=[["shared",v===1?2n:4n]]
  }
  return {sizes,rank,aliases:{},dependencies}
}

// v2's permission to install newer target releases disappears when the
// solver finds they are all incompatible and backjumps to the root.
function moving(n=14,threshold=8) {
  const f=fixture(Array(n).fill(4n).map((m,i)=>i?m:2n),{extras:1})
  f.sizes.graphon=2
  f.dependencies.root[1]=[["graphon",6n],["tos",2n]]
  f.pinned=(p,v,q)=>p==="root" && q==="tos" ? false : undefined
  f.dependencies.graphon={
    2:[["proxy0",full(n)&~(bit(threshold)-1n)]],
    1:[["proxy0",bit(threshold)-2n]],
  }
  return f
}

function nativeCase(shared) {
  const f=transitive({siblings:1,rejected:10,excluded:2,lowerEligible:2})
  f.sizes.graphon=2
  f.sizes.wrapt=3
  f.dependencies.root[1]=[["graphon",6n],["tos",2n]]
  f.pinned=(p,v,q)=>q==="tos"?false:undefined
  const recent=f.dependencies.graphon[1]
  f.dependencies.graphon={1:[["proxy0",bit(6)-4n]],2:recent}
  f.dependencies.tos[1]=[["wrapt",bit(shared)]]
  for(let v=1;v<=15;v++) {
    f.dependencies.base[2*v]=[["wrapt",v>=6?8n:v>=3?12n:14n]]
  }
  return f
}
function independentClusters(count){
  const f={
    sizes:{root:1},rank:[],aliases:{},dependencies:{root:{1:[]}},
    families:{},available:{},widened:{},
  }
  const stores=[]
  for(let i=0;i<count;i++){
    const n=p=>p+"-"+i, g=transitive()
    for(const p of g.rank){
      f.rank.push(n(p))
      f.sizes[n(p)]=g.sizes[p]
      if(g.aliases[p])f.aliases[n(p)]=n(g.aliases[p])
      if(g.aliases[p] || p.startsWith("extra"))f.families[n(p)]=n("base")
      f.available[n(p)]=g.available[p]
      f.widened[n(p)]=g.widened[p]
      const rows=f.dependencies[n(p)]={}
      for(const [v,ds] of Object.entries(g.dependencies[p]??{})){
        rows[v]=ds.map(([q,mask])=>[n(q),mask])
      }
    }
    f.dependencies.root[1].push([n("graphon"),2n])
    stores.push([n("tos"),2n])
  }
  f.dependencies.root[1].push(...stores)
  return f
}

const cases={
  dify:transitive(),
  broadTos:{...transitive({padding:16}),pinned:(p,v,q)=>p==="root"&&q==="tos"?false:undefined},
  noExtras:transitive({siblings:0}),
  compatible:transitive({rejected:0}),
  exactPair:paired(),
  moving:moving(37,16),
  twoClusters:independentClusters(2),
  storageOne:nativeCase(1),
  storageTwo:nativeCase(2),
}
function table(options={}) {
  const compact=({keys,...row})=>row
  return Object.entries(cases).flatMap(([scenario,f])=>{
    const trace=capture(f)
    const primed=replay(trace,"stock",options).keys
    return ["cold","revalidated","fresh"].map(cache=>{
      const settings={...options,...cache==="cold"?{}:{primed},revalidate:cache==="revalidated"}
      const rows=Object.fromEntries(["stock","trim","resume"].map(mode=>[mode,replay(trace,mode,settings)]))
      for(const [mode,row] of Object.entries(rows)) {
        if([...row.keys].some(k=>!primed.has(k)))throw Error("unexpected request")
        rows[mode]=compact(row)
      }
      return {scenario,cache,solve:trace.result.counts,...rows}
    })
  })
}

// Validate concatenation against the stock planner under arbitrary deterministic
// selector orderings. Index preferences and stable-first policies need not match
// numerical version order. Gaps model unavailable versions.
function checkPlans(count=100000) {
  let seed=1729, pauses=0
  const roll=n=>{
    seed=(Math.imul(1664525,seed)+1013904223)>>>0
    return Math.floor(n*seed/2**32)
  }
  for(let i=0;i<count;i++){
    const n=12, v=1+roll(n)
    const random=()=>BigInt(roll(1<<(n+1)))
    const permanent=random()|bit(v)
    const observed=(permanent & random())|bit(v)
    const mask=(observed & random() & ~1n)|bit(v)
    const available=random()|bit(v)
    const ranking=Array.from({length:n},(_,i)=>i+1)
    for(let j=n-1;j>0;j--){
      const k=roll(j+1)
      ;[ranking[j],ranking[k]]=[ranking[k],ranking[j]]
    }
    const wheels=random(), end=roll(2*n)
    const frozen=Object.freeze({
      v,mask,permanent,observed,limit:roll(24)+1,ascending:!!roll(2),
      select:r=>ranking.find(v=>bit(v)&available&r),
      eligible:v=>!!(bit(v)&wheels),
      abort:v=>v===end,
    })
    const expected=plan(frozen).sent
    const {sent,tail}=plan({...frozen,mode:"resume"})
    if(tail){
      const resumed=Object.freeze({...frozen,...tail})
      const a=plan(resumed), b=plan(resumed)
      if(a.sent.toString()!==b.sent.toString() || a.tail)throw Error("resume mutated")
      sent.push(...a.sent)
      pauses++
    }
    if(sent.toString()!==expected.toString())throw Error("candidate order changed")
  }
  return {checks:count,pauses}
}

function sensitivity(){
  const summary={}
  for(let n=8;n<=40;n++)for(let k=2;k<n;k++) {
    const t=capture(moving(n,k)), snapshot=replay(t,'stock').keys
    for(const warm of [false,true])for(const slots of [2,8,128])for(const rate of [2048,1048576]){
      const options={slots,rate,...(warm?{primed:snapshot}:{})}
      const ref=replay(t,'stock',options).modeledDrainedMs
      for(const strategy of ["trim","resume"]){
        const trial=replay(t,strategy,options).modeledDrainedMs
        const row=summary[(warm?"warm/":"cold/")+(strategy===true?"trim":strategy)]??={n:0,win:0,loss:0,maxRatio:1}
        row.n++
        row.win+=Number(trial<ref-1e-8)
        row.loss+=Number(trial>ref+1e-8)
        if(trial/ref>row.maxRatio){
          row.maxRatio=trial/ref
          row.worst={n,k,slots,rate,ref,trial}
        }
      }
    }
  }
  return summary
}
function bandwidth(shared,slots=16) {
  return table({shared,slots,rate:4*1024**2/1000})
    .filter(r=>["dify","broadTos","moving","exactPair"].includes(r.scenario))
}
console.log(JSON.stringify({
  policy:checkPlans(),table:table(),moving:sensitivity(),
  bandwidth:{shared:bandwidth(true),perResponse:bandwidth(false),uncongested:bandwidth(false,128)}
},null,2))
