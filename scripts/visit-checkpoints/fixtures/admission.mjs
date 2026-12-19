// SPDX-License-Identifier: MPL-2.0
import {stripped,settings,traceCase,replay as simulate,delta,read} from "./simulate.mjs"
import {unpack} from "./pack.mjs"

function network({slots=16,latency=20,rate=4*1024**2/1000,primed=new Set(),revalidate=true,shared=true,simpleSize=65536,promote=false}={}) {
  const jobs=new Map(),active=new Set(),waiting=new Set()
  let seq=0,now=0,link=0,bytes=0,requests=0,simple=0,urgent,promotions=0
  const done=key=>jobs.get(key)?.done
  function start(){
    while(waiting.size && active.size<slots){
      const first=waiting.values().next().value
      const job=waiting.has(urgent)?urgent:first
      if(job!==first)promotions++
      waiting.delete(job)
      job.end=Math.max(now+latency,shared?link:0)+job.size/rate
      active.add(job)
      link=Math.max(link,job.end)
    }
  }
  function queue(key,then) {
    if(!jobs.has(key)){
      const job={key,callbacks:[]}
      jobs.set(key,job)
      if(primed.has(key) && !revalidate)job.done=true
      else{
        if(key.startsWith("/"))simple++
        job.size=primed.has(key)?256:key.startsWith("/")?simpleSize:16384
        bytes+=job.size
        requests++
        waiting.add(job)
        start()
      }
    }
    if(then) {
      if(done(key))then()
      else {
        const j=jobs.get(key)
        j.seq??=seq++
        j.callbacks.push(then)
      }
    }
  }
  function step(){
    let earliest=Infinity
    for(const job of active)earliest=Math.min(earliest,job.end)
    if(!Number.isFinite(earliest) || earliest<now)throw Error("invalid clock")
    now=earliest
    const finished=[]
    for(const job of active)if(job.end===earliest){
      active.delete(job)
      job.done=true
      if(job.callbacks.length)finished.push(job)
    }
    start()
    if(finished.length>1)finished.sort((a,b)=>a.seq-b.seq)
    for(const job of finished)for(const cb of job.callbacks)cb()
  }
  function wait(key){
    if(!jobs.has(key))throw Error("unscheduled request")
    if(promote)urgent=jobs.get(key)
    while(!done(key))step()
    urgent=undefined
  }
  return {queue,wait,done,keys:()=>new Set(jobs.keys()),
    result(){
      const modeledDemandMs=now
      while(active.size)step()
      return {modeledDemandMs,modeledDrainedMs:now,requests,simple,bytes,promotions}
    }
  }
}
const replay=(t,mode,options)=>simulate(t,mode,{...options,makeNetwork:network})

const profiles=[
 ...settings,
 {cache:"cold",shared:true,slots:4},
 {cache:"cold",shared:true,slots:50},
 {cache:"stale",shared:true,slots:50}
]
function testStrategies(c,tag,upgrade,previous){
 const t=stripped(traceCase(c,tag,upgrade,false))
 const stockCache=replay(t,"stock").keys
 const rows=profiles.map(({cache,...opts},i)=>{
   const opt=cache==="cold"?opts:{...opts,primed:stockCache,revalidate:cache==="stale"}
   const record=r=>[r.modeledDrainedMs,r.requests,r.promotions]
   const raw=replay(t,"stock",opt),base=record(raw)
   if(previous?.[i] && String(base.slice(0,2))!==String(previous[i][0].slice(1,3)))throw Error("FIFO mismatch at "+i)
   const changes=[{freeze:5},{promote:true},{freeze:5,promote:true}].map(o=>{
     if(o.freeze && !o.promote && !raw.batches.length)return 0
     const trial=replay(t,"stock",{...opt,...o})
     if([...trial.keys].some(k=>!raw.keys.has(k)) || (!o.freeze && raw.keys.size!==trial.keys.size))throw Error("request set")
     return delta(record(trial),base)
   })
   return [base,...changes]
 })
 return {tag,upgrade,jumps:t.stats.jumps,rows}
}
function summarizeStrategies(results){
 return profiles.map((setting,i)=>{
   const summary=Object.fromEntries(["freeze","promote","both"].map((name,j)=>{
     function agg(rows){
       const deltas=rows.map(r=>r.rows[i][j+1]?.[0]??0).sort((a,b)=>a-b)
       const pct=rows.filter(r=>r.rows[i][0][0]).map(r=>100*(r.rows[i][j+1]?.[0]??0)/r.rows[i][0][0]).sort((a,b)=>a-b)
       const ends=a=>a.length?[a[0],a[Math.floor(a.length/2)],a.at(-1)]:[]
       return {n:rows.length,faster:deltas.filter(x=>x<-1e-8).length,slower:deltas.filter(x=>x>1e-8).length,msMinMedianMax:ends(deltas),pctMinMedianMax:ends(pct)}
     }
     return [name,{all:agg(results),backjump:agg(results.filter(r=>r.jumps)),ordinary:agg(results.filter(r=>!r.jumps))}]
   }))
   return {setting,summary}
 })
}
const cases=unpack({pool:read("pool.jsonl"),index:read("index.json")})
const previous=JSON.parse(read("runs.json")).rows
const rows=previous.map(({tag,upgrade,network})=>testStrategies(cases[tag],tag,upgrade,network))
console.log(JSON.stringify({summary:summarizeStrategies(rows),rows}))
