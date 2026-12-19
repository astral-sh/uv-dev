// SPDX-License-Identifier: MPL-2.0

const check = (ok, msg="unexpected event") => { if (!ok) throw Error(msg) }
function uint(s) {
  check(/^(0|[1-9]\d*)$/.test(s) && Number.isSafeInteger(+s), "invalid integer "+s)
  return +s
}
const arity = {begin:1, end:1, roots:1, enter:1, clone:3, move:0, env:1, exit:1,
  query:4, hit:1, search:1, initial:0, batch:2, attempt:2, rejected:2, empty:0,
  "registry-pick":2, "version-fork":0, outcome:1, direct:0, propagation:0, auto:2, manual:2}
const fork = f => ({added:new Set(f?.added), tried:new Set(f?.tried),
  counts:new Map(f?.counts), last:new Map(f?.last), selected:new Map(f?.selected)})
const copies = ([a=0,b=0,c=0]=[]) => ({tried:a, dependencies:b, selections:c})
const addTo = (a,b) => { for (const k in b) a[k]+=b[k] }

function reader(variant, thread) {
  check(["stock","combined"].includes(variant))
  const names=new Set(), pairs=new Set(), pending=[], sequence=[]
  const work=()=>({queries:0,searches:0,hits:0,initial:0,registryPicks:0,attempts:0,rejected:0})
  const r={variant,thread,status:"truncated",roots:null,allNodes:work(),namedNodes:work(),
    fastPaths:0,batches:0,directConflicts:0,propagationConflicts:0,
    automatic:{calls:0,effective:0,levels:0},manual:{calls:0,effective:0,levels:0},
    observedCopies:copies(),stockEquivalent:copies(),branches:[]}
  let group, f, node, q
  function tally(k) {
    r.allNodes[k]++
    if (q.name!=="-") r.namedNodes[k]++
  }
  function next(tag,args) {
    const [a,b,c,d]=args
    // Include clone/move decisions in the digest but omit the changed copy payload.
    sequence.push(JSON.stringify(tag==="clone"?[tag]:[tag,...args])+"\n")
    switch(tag) {
      case "roots":
        check(r.roots===null)
        r.roots=uint(a)
        for(let i=0;i<r.roots;i++) pending.push({left:1, f:fork(), parent:null})
        break
      case "enter":
        check(!node && pending.length===uint(a)+1)
        group=pending.pop()
        node={parent:group.parent,env:null,queriesOnEntry:r.allNodes.queries}
        r.branches.push(node)
        break
      case "clone":
      case "move": {
        check(node && !f)
        const clone = --group.left>0
        check(clone===(tag==="clone"), "clone of unexpected sibling")
        f=clone?fork(group.f):group.f
        node.stockEquivalent=clone?copies([f.tried.size,f.added.size,f.selected.size]):copies()
        node.observedCopies=copies(args.map(uint))
        const expected=variant==="stock"?node.stockEquivalent:copies()
        check(Object.keys(expected).every(k=>expected[k]===node.observedCopies[k]),
          "observed copies differ from reconstructed table sizes")
        addTo(r.stockEquivalent,node.stockEquivalent)
        addTo(r.observedCopies,node.observedCopies)
        f.selected.clear()
        break
      }
      case "env":
        check(f && node.env===null)
        node.env=a
        break
      case "exit": {
        check(f && node.env!==null && !q)
        node.children=uint(a)
        node.localQueries=r.allNodes.queries-node.queriesOnEntry
        const children={left:node.children,f,parent:r.branches.length-1}
        for(let i=0;i<node.children;i++) pending.push(children)
        node=f=group=undefined
        break
      }
      case "query":
        check(f && node.env!==null && !q && ["true","false"].includes(c)
          && ["implicit","url","index"].includes(d))
        q={id:a,name:b,base:c==="true",origin:d}
        tally("queries")
        if (b!=="-") names.add(b)
        break
      case "search":
      case "hit":
      case "initial": {
        check(q && !q.path)
        q.path=tag
        if (tag!=="initial") {
          q.range=uint(a)
          const cached=q.origin==="implicit" && f.selected.get(q.id)?.range===q.range
          check(cached===(tag==="hit"), "selected range cache mismatch")
        }
        tally({hit:"hits",initial:"initial",search:"searches"}[tag])
        break
      }
      case "batch":
        check(q?.path && q.name===a && q.vid===undefined && q.batch===undefined)
        q.batch=uint(b)
        r.batches++
        break
      case "registry-pick":
        check(q?.path==="search" && q.origin!=="url" && q.name!=="-" && q.pick===undefined)
        q.pick=uint(a)
        pairs.add(q.name+"@"+a)
        tally("registryPicks")
        break
      case "attempt": {
        check(q?.path && q.vid===undefined)
        q.vid=uint(a)
        tally("attempts")
        const key=q.name+"@"+a, n=f.counts.get(q.name)??0, prev=f.last.get(q.name)??0
        const due=q.base && q.origin!=="url" && q.path!=="initial"
          && ([5,10,20].some(x=>prev<x && n>=x) || n-prev>=20)
        check(q.batch===(due?n:undefined), "prefetch batch mismatch")
        if (due) f.last.set(q.name,n)
        if (q.name!=="-") pairs.add(key)
        if (q.base && !f.tried.has(key)) {
          f.tried.add(key)
          f.counts.set(q.name,n+1)
        }
        if (q.path==="search" && q.origin==="implicit")
          f.selected.set(q.id,{range:q.range,vid:q.vid})
        if (q.path==="hit") check(f.selected.get(q.id)?.vid===q.vid)
        break
      }
      case "empty":
      case "version-fork":
      case "rejected":
        check(q?.path==="search" && q.batch===undefined && q.vid===undefined)
        if(tag==="rejected") {
          uint(a)
          if(q.name!=="-") pairs.add(q.name+"@"+a)
          tally("rejected")
        }
        q=undefined
        break
      case "outcome": {
        check(q?.vid!==undefined && ["added","split","unavailable","python","replay"].includes(a))
        const key=q.id+"@"+q.vid
        check(f.added.has(key)===(a==="replay"), "added-dependencies fast path mismatch")
        if(a==="added" || a==="split") f.added.add(key)
        if(a==="replay") r.fastPaths++
        q=undefined
        break
      }
      case "direct":
      case "propagation":
        check(f)
        r[tag==="direct"?"directConflicts":"propagationConflicts"]++
        break
      case "auto":
      case "manual": {
        check(f && uint(a)>=uint(b))
        const stat=tag==="auto"?r.automatic:r.manual
        stat.calls++
        stat.effective+=Number(+a>+b)
        stat.levels+=a-b
        break
      }
      case "end":
        check(a==="error" || (a==="ok" && r.roots!==null && !node && !pending.length))
        r.status=a
        break
      default: throw Error("unexpected "+tag)
    }
  }
  return {next,finish:()=>({...r,distinctQueriedNames:names.size,
    distinctCandidatePairs:pairs.size,sequence})}
}

export function report(log) {
  const active=new Map(),solves=[]
  for(const [i,line] of log.split(/\r?\n/).entries()) {
    if (!line.startsWith("UV_HISTORY")) continue
    const [prefix,pid,tid,tag,...args]=line.split("\t")
    try {
      uint(pid)
      check(prefix==="UV_HISTORY" && /^ThreadId\(\d+\)$/.test(tid)
        && Object.hasOwn(arity,tag) && args.length===arity[tag], "malformed record")
      const key=pid+"/"+tid
      if (tag==="begin") {
        check(!active.has(key))
        const solve=reader(args[0],key)
        active.set(key,solve)
        solves.push(solve)
      } else {
        check(active.has(key), "missing solve start")
        active.get(key).next(tag,args)
        if (tag==="end") active.delete(key)
      }
    } catch (e) { throw Error("line "+(i+1)+" ("+tag+"), "+e.message) }
  }
  check(solves.length, "log contains no solve")
  return solves.map(s=>s.finish())
}

export function compare(stock, combined) {
  check(stock.length && stock.every(s=>s.variant==="stock" && s.status==="ok"))
  check(combined.length && combined.every(s=>s.variant==="combined" && s.status==="ok"))
  check(stock.length===combined.length, "number of solves differs")
  const pool=new Set(combined)
  for (const a of stock) {
    let n=-1, b
    for (const candidate of pool) {
      let i=0
      while(i<a.sequence.length && a.sequence[i]===candidate.sequence[i]) i++
      if(i>n) { n=i; b=candidate }
      if(i===a.sequence.length && i===candidate.sequence.length) { b=candidate; break }
    }
    if (n!==a.sequence.length || n!==b.sequence.length) {
      throw Error("first differing event in closest pair "+a.thread+" / "+b.thread
        +" at event "+n+" ["+a.sequence[n]+"] vs ["+b.sequence[n]+"]"
        +"\nPreceding events\n"+a.sequence.slice(Math.max(0,n-8),n).join(""))
    }
    pool.delete(b)
  }
}
