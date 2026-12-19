// SPDX-License-Identifier: MPL-2.0
import {dispatch} from "./source.mjs"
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

class Journal {
  ps=[]
  positions=new Map()
  edits=[]
  protected=[0,0]
  cost={...zero(),checkpoints:0,journalWrites:0,coalesced:0,peakJournal:0,
    truncatedPackages:0,truncatedVersions:0,demotions:0,protectedWrites:0}
  checkpoint(){
    this.cost.checkpoints++
    return [this.ps.length,this.edits.length]
  }
  resume([n,k],next=[0,0]){
    assert(n<=this.ps.length && k<=this.edits.length && next[0]<=n && next[1]<=k,"non-DFS fork")
    while(this.edits.length>k){
      const [i,op,arg]=this.edits.pop()
      if(i>=n)continue // discarded altogether by the outer truncate
      const row=this.ps[i]
      if(op==="truncate"){
        this.cost.truncatedVersions+=row.vs.length-arg
        while(row.vs.length>arg)row.indices.delete(row.vs.pop()[0])
      }else{
        assert(row.vs[arg][1]===true)
        row.vs[arg][1]=false;this.cost.demotions++
      }
    }
    while(this.ps.length>n){
      this.positions.delete(this.ps.pop().id)
      this.cost.truncatedPackages++
    }
    this.protected=next
  }
  save(i,op,arg){
    if(i>=this.protected[0])return
    const c=this.cost,last=this.edits.at(-1)
    c.protectedWrites++
    if(op==="truncate" && this.edits.length>this.protected[1]
        && last[0]===i && last[1]===op){
      c.coalesced++
    }else{
      this.edits.push([i,op,arg])
      c.journalWrites++;c.peakJournal=Math.max(c.peakJournal,this.edits.length)
    }
  }
  choose(pkg,version,outcome,mode,last){
    const {cost:c}=this
    c.choices++
    const i=this.positions.get(pkg.id),row=this.ps[i],n=row?.vs.length??0
    const j=row?.indices.get(version)
    let batch=0
    if(mode==="registry" && pkg.base && n>=5){
      const p=last.get(pkg.name)??0
      if(!p || [5,10,20].some(t=>p<t && n>=t) || n-p>=20){
        c.permanentQueries++;c.batchStarts++;last.set(pkg.name,n);batch=Math.min(50,n)
      }
    }
    if(row?.vs[j]?.[1]){
      c.fastPaths++;return 2*batch+1
    }
    const added=dispatch[outcome]==="added"
    if(!added && !pkg.base)return 2*batch
    if(!row){
      this.positions.set(pkg.id,this.ps.length)
      this.ps.push({id:pkg.id,indices:new Map([[version,0]]),vs:[[version,added]]})
      c.versionClonesOnInsert++
    }else if(j!==undefined){
      if(added){
        this.save(i,"demote",j)
        row.vs[j][1]=true
      }
    }else{
      this.save(i,"truncate",n)
      row.indices.set(version,n)
      row.vs.push([version,added])
      if(n===1){
        c.innerTablesCreated++
        c.versionClonesOnInsert++
      }
      c.versionClonesOnInsert++
    }
    return 2*batch
  }
  check(fork){
    const [baseline]=fork.hist
    const ids=new Set()
    for(const pkg of fork.ps.values()){
      const added=baseline.rows.get(pkg.id)??new Set(),row=this.ps[this.positions.get(pkg.id)]
      const expected=pkg.base?baseline.tried.get(pkg.name)??new Set():added
      assert(expected.size===(row?.vs.length??0))
      if(!row)continue
      ids.add(pkg.id)
      for(const [v,isAdded] of row.vs)assert(expected.has(v) && added.has(v)===isAdded)
    }
    assert(ids.size===this.ps.length)
  }
}

class Overflow {
  protectedEnd=0
  ps=[]
  more=[]
  positions=new Map()
  byKey=new Map()
  promotions=[]
  protected=[0,0,0]
  cost={...zero(),checkpoints:0,overflowProbes:0,journalWrites:0,peakJournal:0,
    firstTruncated:0,overflowTruncated:0,countsDecremented:0,restorationChecks:0,demotions:0}
  checkpoint(){
    this.cost.checkpoints++
    return [this.ps.length,this.more.length,this.promotions.length]
  }
  protect(current,next=[0,0,0]){
    assert(String(current)===String([this.ps.length,this.more.length,this.promotions.length]))
    this.protected=next
  }
  rewind([n,m,k]){
    assert(n<=this.ps.length && m<=this.more.length && k<=this.promotions.length)
    while(this.promotions.length>k){
      const row=this.promotions.pop()
      assert(row.added)
      row.added=false
      this.cost.demotions++
    }
    while(this.ps.length>n){
      this.positions.delete(this.ps.pop().id)
      this.cost.firstTruncated++
    }
    if(n)for(let j=m;j<this.protectedEnd;j++){
      this.cost.restorationChecks++
      const owner=this.more[j].owner
      if(owner<n){
        this.ps[owner].count--
        this.cost.countsDecremented++
      }
    }
    this.protectedEnd=Math.min(m,this.protectedEnd)
    while(this.more.length>m){
      const {owner,v}=this.more.pop()
      this.byKey.delete(owner+"@"+v)
      this.cost.overflowTruncated++
    }
  }
  choose(p,v,outcome,mode,last){
    const c=this.cost,i=this.positions.get(p.id),row=this.ps[i],n=row?.count??0
    c.choices++
    let batch=0
    if(p.base && mode==="registry" && n>=5){
      const prev=last.get(p.name)??0
      if(prev<5 || n>=10 && prev<10 || n>=20 && (prev<20 || n-prev>=20)){
        batch=Math.min(50,n);last.set(p.name,n);c.batchStarts++;c.permanentQueries++
      }
    }
    let hit,j,protect
    if(row?.v===v){
      hit=row
      protect=i<this.protected[0]
    }else if(n>1){
      c.overflowProbes++
      j=this.byKey.get(i+"@"+v)
      hit=this.more[j]
      protect=j<this.protected[1]
    }
    if(hit?.added){
      c.fastPaths++
      return batch*2+1
    }
    const added=dispatch[outcome]==="added"
    if(!p.base && !added)return batch*2
    if(row && !hit)c.overflowProbes++  // overflow insert
    if(hit){
      if(added){
        if(protect){
          this.promotions.push(hit)
          c.journalWrites++
          c.peakJournal=Math.max(c.peakJournal,this.promotions.length)
        }
        hit.added=true
      }
    }else if(row){
      this.byKey.set(i+"@"+v,this.more.length)
      this.more.push({owner:i,v,added})
      if(i<this.protected[0])this.protectedEnd=this.more.length
      row.count++;c.versionClonesOnInsert++
    }else{
      this.positions.set(p.id,this.ps.length)
      this.ps.push({id:p.id,count:1,v,added})
      c.versionClonesOnInsert++
    }
    return batch*2
  }
  check(fork){
    const [baseline]=fork.hist,rows=this.ps.map(({v,added})=>new Map([[v,added]]))
    for(const {owner,v,added} of this.more){
      assert(!rows[owner].has(v));rows[owner].set(v,added)
    }
    for(const p of fork.ps.values()){
      const i=this.positions.get(p.id),added=baseline.rows.get(p.id)??new Set()
      const expected=p.base?baseline.tried.get(p.name)??new Set():added
      assert((rows[i]?.size??0)===expected.size)
      assert((this.ps[i]?.count??0)===expected.size)
      for(const v of expected)assert(rows[i].get(v)===added.has(v))
    }
    const ids=new Set(Array.from(fork.ps.values(),p=>p.id))
    assert(this.ps.every(r=>ids.has(r.id)))
  }
}
export {assert,variants,visitCosts,Fork,Journal,Overflow}
