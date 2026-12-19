// SPDX-License-Identifier: MPL-2.0
// Finite-domain model of PubGrub propagation on lazy dependency clauses.
// Bit zero encodes absence. Positive versions are ordered integer labels.
function solve({sizes, dependencies, rank, aliases, preference}, live, adaptive=false) {
  const bit = v => 1n << BigInt(v)
  const full = p => bit(sizes[p] + 1) - 1n
  const not = (p, mask) => full(p) ^ mask
  const domain = p => trail.findLast(a => a.p === p)?.domain ?? full(p)
  const counts = {attempts:0, distinct:0, baseReads:0, jumps:0, aliasClauses:0}
  const priority = new Map(), dirty = new Set()
  const affected = new Set()
  const firstSibling = rank.findIndex(q=>q==="base" || aliases[q]==="base")
  let retry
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
    for (const [q,m] of deps) if (aliases[q]) edge(q,m,aliases[q],m)
    return deps.map(([q,m]) => edge(p,bit(v),q,m))
  }
  function decided() {
    return new Map(trail.filter(a=>!a.cause).map(a=>[a.p,a.domain.toString(2).length-1]))
  }

  let next = "root", steps = 0
  assign("root",bit(1),null)
  load("root",1)
  while (propagate(next)) {
    if (++steps > 100000) throw Error("step limit")
    const solution = decided()
    const eligible = rank.filter(p => !solution.has(p) && !(domain(p) & 1n))
    for (const p of eligible) if (dirty.has(p) || !priority.has(p)) {
      priority.set(p,retry===p || affected.has(p) ? firstSibling-0.5 : rank.indexOf(p))
    }
    dirty.clear()
    retry = undefined
    const p = eligible.sort((a,b)=>priority.get(a)-priority.get(b))[0]
    priority.delete(p)
    if (p === undefined) return {counts, solution}
    next = p
    const base = aliases[p]
    const excluded = live && base && (domain(p) & not(p,domain(base)))
    if (excluded) {
      edge(p,excluded,base,excluded)
      counts.aliasClauses++
      continue
    }
    const preferred = preference?.[p]
    const v = preferred && (domain(p) & bit(preferred)) ? preferred : domain(p).toString(2).length-1
    counts.attempts++
    const key = JSON.stringify([p,v])
    if (!visited.has(key)) {
      visited.add(key)
      counts.distinct++
      if (p === "base") counts.baseReads++
      const added = load(p,v)
      // After the first backtrack, PubGrub checks for direct conflicts before deciding.
      if (counts.jumps && added.some(c =>
        relation(c,q=>q===p ? bit(v) : domain(q))?.length === 0
      )) {
        if (adaptive && p === "base") {
          if (adaptive === 'once') retry=p
          else affected.add(p)
        }
        continue
      }
    }
    level++
    assign(p,bit(v),null)
  }
  return {counts,solution:null}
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

const modes = [
  ["discovery", false,false,false],
  ["retry", false,false,"once"],
  ["retry+domain", false,true,"once"],
  ["adaptive", false,false,true],
  ["domain", false,true,false],
  ["adaptive+domain", false,true,true],
  ["base-first", true,false,false],
  ["base-first+domain", true,true,false],
]
const labels = ["0.21.5","0.22.6","0.22.10","0.22.12","0.22.16","0.22.18","0.22.20","0.22.21","0.22.22","0.22.23","0.22.26","0.22.27","0.22.28","0.22.29","0.22.30","0.22.31","0.22.32","0.23.0","0.23.1","0.24.0","0.24.1","0.25.0","0.25.2","0.27.1","0.27.5"]
const sequence = labels.map((_,i)=>i ? 4n : 2n)

function runMatrix() {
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
      const {counts,solution} = solve(f,live,adaptive)
      const chosen = solution ? labels[solution.get("base")-1] : null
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

console.log(JSON.stringify(runMatrix(), null, 2))
console.log(checkOracle(), 'oracle checks passed')
