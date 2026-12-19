// SPDX-License-Identifier: MPL-2.0
// Adapted fleet solver. See README.md for provenance.
import {readFileSync} from "node:fs"
import {pathToFileURL} from "node:url"
import {unpack} from "./pack.mjs"

const solve = (function solve({names, pkgs, locked}, {
    minKeep = Infinity, guard = false, upgrade = null, threshold = 5,
    repairsEnabled = true, maxWork = 5e6, log = () => {}, priority,
    highest = true, widen = true, audit = false, afterPropagation, emit, afterDemand
} = {}) {
    const stats = Object.fromEntries(
        ("attempts searches propagations clauseVisits relations conflicts immediate " +
         "resolutions jumps manual short kept vetoes invalidations repairs interrupted"
        ).split(" ").map(s => [s,0]));
    const full = pkgs.map(p => p.full), hist = names.map(() => []);
    const db = names.map(() => []), merged = names.map(() => new Map());
    const discovery = new Map([[0,0]]), rank = new Int8Array(names.length);
    rank[0] = 4;
    const sampled = new Set(), sampledPackages = new Set();
    const early = [], late = [], affected = names.map(() => 0), culprit = affected.slice();
    const epochs = [0], dirty = new Set(), heap = new Map();
    const repairs = new Set(), stack = [];
    let shallowest=Infinity; const targets=[]
    const previsits=new Map()
    let level = 0, clock = 0, delayed = 0, barrier = 0, order = [], next = 0;

    function register(c) {
        for (const p of c.keys()) db[p].push(c);
        return c;
    }

    function record(p, c) {
        let binary = false;
        for (const q of c.keys()) {
            if (q === p) continue;
            binary = true;
            if (++culprit[q] === threshold) late.push(q);
        }
        if (binary && ++affected[next] === threshold) early.push(next);
    }

    function mark(c) {
        c.level = level;
        c.epoch = epochs[level];
    }

    const last = p => hist[p].at(-1);
    const domain = p => last(p)?.domain ?? full[p];
    const potential = p => last(p)?.cause && !(domain(p) & 1n);

    function assign(p, term, cause, release) {
        const narrowed = domain(p) & term;
        if (!narrowed || (last(p) && !last(p).cause)) throw Error("bad assignment");
        if (!last(p)) order.push(p);
        if (!cause) {
            const ix = order.indexOf(p);
            [order[level], order[ix]] = [order[ix], order[level]];
            ++level;
            epochs[level] ??= 0;
        } else if (!(narrowed & 1n)) {
            dirty.add(p);
        }
        hist[p].push({level, clock: clock++, domain: narrowed, term, cause, release});
    }

    function derive(p, c) {
        if (audit && relation(c) !== p) throw Error("cause is not unit");
        assign(p, full[p] ^ c.get(p), c);
        if (!stack.includes(p)) stack.push(p);
        mark(c);
    }

    function backtrack(to) {
        shallowest=Math.min(shallowest,to); targets.push(to)
        if (to >= level || to < 0) throw Error("invalid jump");
        log(["jump",level,to,delayed]);
        const repair = to < delayed;
        if (repair) ++stats.invalidations;
        delayed = Math.min(to, delayed);
        barrier = Math.min(to, barrier);
        while (level > to) ++epochs[level--];
        order = order.filter(p => {
            if (last(p).level > to) {
                if (repair && repairsEnabled) repairs.add(p);
                do hist[p].pop(); while (last(p)?.level > to);
                if (!last(p)) return false;
                heap.delete(p);
            }
            if (potential(p) && !heap.has(p)) dirty.add(p);
            return true;
        });
    }

    const SAT = -1, CONTRADICTED = -2, INCONCLUSIVE = -3;
    function relation(c, hypothetical, bit) {
        ++stats.relations;
        let unit = SAT;
        for (const [p,t] of c) {
            const d = p === hypothetical ? bit : last(p)?.domain;
            if (d !== undefined) {
                if (!(d & t)) return CONTRADICTED;
                if ((d & t) === d) continue;
            }
            if (unit !== SAT) return INCONCLUSIVE;
            unit = p;
        }
        return unit;
    }


    // Every suffix records its lowest current decision priority. A package
    // outside the prefix may preempt any decision made after it was required.
    function respectsFrontier(prev,h,pivot,clause) {
        const score = p => rank[p]*1e6-discovery.get(p);
        const suffix = [];
        suffix[h] = Infinity;
        for (let d = h-1; d >= prev; --d)
            suffix[d] = Math.min(suffix[d+1],score(order[d]));
        for (let i = h; i < order.length; ++i) {
            const p = order[i];
            const since = p === pivot && (clause.get(p) & 1n)
                ? prev : hist[p].find(e => !(e.domain & 1n))?.level ?? Infinity;
            if (since < h && score(p) > suffix[Math.max(prev,since)]) return false;
        }
        return true;
    }

    function resolve(c) {
        let changed = false;
        for (;;) {
            ++stats.resolutions;
            if (!c.size || (c.size === 1 && ((c.get(0) ?? 0n) & 2n))) return false;
            let p, latest;
            const satisfiers = [];
            for (const [q,t] of c) {
                const s = hist[q].find(e => !(e.domain & ~t));
                if (!s) throw Error("no satisfier");
                satisfiers.push([q,s]);
                if (!latest || s.clock > latest.clock) [p,latest] = [q,s];
            }
            const residual = latest.term & ~c.get(p);
            let prev = Math.max(1,hist[p].find(e => !(e.domain & residual)).level);
            for (const [q,s] of satisfiers) if (q !== p) prev = Math.max(prev,s.level);
            if (prev < latest.level) {
                let target = prev;
                const h = latest.level - 1;
                if (h - prev >= minKeep && h >= delayed) {
                    if (guard === "frontier" ? !respectsFrontier(prev,h,p,c) : guard && barrier > prev) {
                        ++stats.vetoes;
                    } else {
                        delayed = target = h;
                        ++stats.short;
                        stats.kept += h-prev;
                    }
                }
                log(["asserting",names[p],prev,latest.level,barrier,target]);
                ++stats.jumps;
                backtrack(target);
                if (changed) register(c);
                record(p,c);
                stack.length = 0;
                derive(p,c);
                return true;
            }
            const out = new Map(c);
            out.delete(p);
            for (const [q,t] of latest.cause)
                if (q !== p) out.set(q,t & (out.get(q) ?? full[q]));
            const pivot = latest.cause.get(p) | c.get(p);
            if (pivot !== full[p]) out.set(p,pivot);
            record(p,out);
            c = out;
            changed = true;
        }
    }

    function propagate() {
        stack.push(next);
        scan: while (stack.length || repairs.size) {
            const repairing = !stack.length;
            const p = repairing ? [...repairs].at(-1) : stack.pop();
            if (repairing) ++stats.repairs;
            if (++stats.propagations > maxWork) throw Error("propagation limit");
            for (let i = db[p].length-1; i >= 0; --i) {
                const c = db[p][i];
                ++stats.clauseVisits;
                if (c.epoch !== undefined && c.epoch === epochs[c.level]) continue;
                const unit = relation(c);
                if (unit === SAT) {
                    ++stats.conflicts;
                    if (repairing) ++stats.interrupted;
                    if (!resolve(c)) return false;
                    continue scan;
                }
                if (unit >= 0) derive(unit,c);
                if (unit === CONTRADICTED) mark(c);
            }
            if (repairing) repairs.delete(p);
        }
        return true;
    }

    function reprioritize() {
        for (const p of early) {
            if (!p || rank[p] === 2) continue;
            barrier = level;
            rank[p] = 2;
        }
        for (const p of late) {
            if (!p || rank[p] === 1 || rank[p] === 2) continue;
            barrier = level;
            rank[p] = 1;
            manual(p);
        }
        early.length = late.length = 0;
    }

    function manual(p) {
        const entry = last(p);
        if (entry && !entry.cause) {
            ++stats.manual;
            backtrack(entry.level-1);
        }
    }

    function visitSuffix(){
        for(const p of order.slice(level)) if(last(p).level===level && potential(p) && domain(p)!==previsits.get(p)){
            previsits.set(p,domain(p))
            emit({event:"visit",p:names[p],mask:domain(p)})
        }
    }
    let refreshed
    function choose() {
        refreshed=afterDemand ? new Set(dirty) : []
        for (const p of dirty) {
            if (!potential(p)) continue;
            const score = priority ? priority(p,domain(p),{affected,culprit}) : rank[p]*1e6;
            heap.set(p, score-discovery.get(p));
        }
        dirty.clear();
        let packageId, best = -Infinity;
        for (const [p,score] of heap) {
            if (!potential(p)) heap.delete(p);
            else if (score > best) [packageId,best] = [p,score];
        }
        heap.delete(packageId);
        return packageId;
    }

    function discover(p,r) {
        const incoming = r.deps.map(([q,range,singleton]) => {
            emit({event:'simple',p:names[q]})
            const seen = discovery.has(q);
            if (!seen) discovery.set(q,discovery.size);
            if (singleton && rank[q] < 3) {
                if (seen) barrier = level;
                rank[q] = 3;
            }
            const dependent = widen ? r.gap : r.bit;
            const c = new Map([[p,dependent]]);
            if (q === p) {
                c.set(p,dependent & ~range);
                return register(c);
            }
            if (range) c.set(q,full[q] ^ range);
            if (!merged[p].has(q)) merged[p].set(q,new Map());
            const bucket = merged[p].get(q);
            const prev = bucket.get(range);
            let combination = c;
            if (prev) {
                combination = new Map(c);
                combination.set(p,dependent | prev.get(p));
                for (const k of prev.keys()) db[k].splice(db[k].indexOf(prev),1);
            }
            bucket.set(range,register(combination));
            return c;
        });
        if (stats.jumps || stats.manual)
            return incoming.find(c => relation(c,p,r.bit) === SAT);
    }

    function finish(sat) {
        stats.pairs = sampled.size;
        stats.packages = sampledPackages.size;
        const solution = sat ? {} : null;
        if (sat) {
            for (const p of order.slice(0,level)) {
                const r = last(p).release;
                solution[names[p]] = r.v;
                for (const [q,range] of r.deps) {
                    if (!last(q)?.release || !(range & last(q).release.bit))
                        throw Error("invalid solution");
                }
            }
            if (!solution[names[0]] || order.some(p => potential(p)))
                throw Error("incomplete solution");
        }
        return {stats,solution};
    }

    register(new Map([[0,full[0] ^ 2n]]));
    for (;;) {
        if (!propagate()) return finish(false);
        visitSuffix()
        reprioritize();
        if (repairs.size) continue;
        if (afterPropagation) {
            afterPropagation({level,manual,hist,stats,db,repairs});
            if (repairs.size) continue;
        }

        next = choose();
        if (next === undefined) return finish(true);
        emit({event:'search',p:names[next]})
        ++stats.searches;
        const range = domain(next);
        const available = r => !!(r.bit & range);
        const prefer = locked?.[next];
        let r;
        if (upgrade !== null && names[next] !== upgrade && prefer && available(prefer))
            r = prefer;
        else if (highest)
            r = pkgs[next].releases.find(available);
        else
            r = pkgs[next].releases.findLast(available);

        if (!r) {
            register(new Map([[next,range]]));
            continue;
        }
        const termAt=k=>hist[next].findLast(a=>a.cause && a.level<=k)?.domain
        emit({event:"select",p:names[next],mask:range,v:highestBit(r.bit),
              permanent:termAt(1),recent:Object.fromEntries([1,2,4,8].map(k=>[k,targets.length?termAt(Math.min(...targets.slice(-k))):undefined])),
              observed:Number.isFinite(shallowest)?termAt(shallowest):undefined})
        if(afterDemand && next && names[next]!=='langflow-base' && !sampled.has(r)) {
            for(const q of refreshed)if(q!==next && potential(q) && domain(q)!==previsits.get(q))
                emit({event:'sibling',p:names[q],mask:domain(q)})
        }
        emit({event:'wait',p:names[next],v:highestBit(r.bit)})
        ++stats.attempts;
        log(["try",names[next],r.v]);
        if (!sampled.has(r)) {
            sampled.add(r);
            sampledPackages.add(next);
            const reject = discover(next,r);
            if (reject) {
                ++stats.immediate;
                record(next,reject);
                continue;
            }
        }
        assign(next,r.bit,null,r);
    }
});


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

// All durations below are simulated milliseconds.
function network({slots=16,latency=20,rate=4*1024**2/1000,primed=new Set(),revalidate=true,shared=true,simpleSize=65536}={}) {
  const free=Array(slots).fill(0), ends=new Map(),callbacks=new Map()
  let now=0,link=0,bytes=0,requests=0,simple=0
  function done(key){return ends.get(key)<=now}
  function queue(key,then) {
    if(!ends.has(key)){
      if(primed.has(key) && !revalidate)ends.set(key,now)
      else {
        if(key.startsWith("/"))simple++
        const size=primed.has(key)?256:key.startsWith("/")?simpleSize:16384
        const i=free.indexOf(Math.min(...free)), start=Math.max(free[i],now)
        const end=Math.max(start+latency,shared?link:0)+size/rate
        free[i]=end
        link=Math.max(link,end)
        ends.set(key,end)
        bytes+=size
        requests++
      }
    }
    if(then){
      if(done(key))then()
      else {
        if(!callbacks.has(key))callbacks.set(key,[])
        callbacks.get(key).push(then)
      }
    }
  }
  function through(t) {
    while(callbacks.size){
      let at=Infinity,next
      for(const key of callbacks.keys())if(ends.get(key)<at){
        at=ends.get(key);next=key
      }
      if(at>t)break
      now=at
      const fs=callbacks.get(next)
      callbacks.delete(next)
      for(const f of fs)f()
    }
  }
  function wait(key) {
    if(!ends.has(key))throw Error("unscheduled "+key)
    const t=Math.max(ends.get(key),now)
    through(t)
    now=t
  }
  return {
    queue,wait,done,
    keys:()=>new Set(ends.keys()),
    result(){
      const modeledDemandMs=now
      through(Infinity)
      return {modeledDemandMs,modeledDrainedMs:Math.max(now,link),requests,simple,bytes}
    }
  }
}
function replay({events,f},mode,options) {
  const net=(options?.makeNetwork??network)(options)
  const used=new Set(events.filter(e=>e.event==='select').map(e=>e.p+'@'+e.v))
  const tried=new Map(), last=new Map(), pending=new Map(), actions=[], batches=[]
  const demanded=new Set()
  const held=new Map()
  let current
  for(const e of events) {
    if(e.event==="prefix" || f.aliases[e.p])continue
    const p=f.families?.[e.p] ?? (e.p.startsWith("extra")?"base":e.p)
    const key=v=>p+"@"+v
    const select=r=>highest(r & (f.available?.[p] ?? full(f.sizes[p])) & ~1n)
    const send=versions=>{for(const v of versions)
      if(!options?.noBatch && (!options?.oracle || used.has(key(v))))net.queue(key(v))
    }
    if(e.event==='wait'){net.wait(key(e.v));continue}
    if(e.event==="simple" || e.event==="search"){
      net.queue("/"+p)
      if(e.event==="search"){net.wait("/"+p);demanded.add("/"+p)}
      continue
    }
    if(e.event==="visit" || e.event==="sibling"){
      if(p!==e.p)continue
      const preference=f.preference?.[p]
      const v=preference && (e.mask & bit(preference)) ? preference : select(e.mask)
      if(e.event==="sibling" && (net.done(current) || options?.gate?.(key(v))===false))continue
      if(v)net.queue("/"+p,()=>net.queue(key(v)))
      continue
    }
    net.queue(key(e.v))
    demanded.add(key(e.v));current=key(e.v)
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
      if(held.has(p) && !history.has(e.v)) {
        const sent=held.get(p);send(sent)
        held.delete(p);actions.push({event:"release",p,sent})
      }
      const n=history.size, previous=last.get(p)??0
      if((!options?.distinct || !history.has(e.v)) && ([5,10,20].some(k=>n>=k && previous<k) || (n>=20 && n-previous>=20))) {
        batches.push(p)
        const frozen={...e,observed:options?.recent?e.recent[options.recent]:e.observed,select,limit:Math.min(n,50)}
        const {sent,tail}=plan({...frozen,mode:pending.has(p)?"stock":mode})
        if(options?.freeze && history.has(e.v) && n>=options.freeze && sent.length){
          if(held.has(p))throw Error("nested hold")
          held.set(p,sent)
          actions.push({event:"hold",p,n,sent})
        }else send(sent)
        if(tail) {
          actions.push({event:"suspend",p,cursor:tail.start,sent})
          pending.set(p,Object.freeze({...frozen,...tail}))
        }
        last.set(p,n)
      }
      history.add(e.v)
      tried.set(p,history)
    }

  }
  return {...net.result(),unconsumed:net.keys().size-demanded.size,actions,batches,keys:net.keys()}
}

const highestBit=highest
function traceCase(c,tag,upgrade,retain) {
  const events=[]
  const f={sizes:{},aliases:Object.create(null),available:{},preference:{},families:{}}
  for(let i=1;i<c.names.length;i++){
    const p=c.names[i], pkg=c.pkgs[i]
    f.families[p]=p
    f.sizes[p]=highest(pkg.full)
    f.available[p]=pkg.releases.reduce((m,r)=>m|r.bit,0n)
    if(upgrade!==null && upgrade!==p && c.locked[i]) f.preference[p]=highest(c.locked[i].bit)
  }
  const emit=e=>{if(e.p!=="$root" && e.p!=="langflow-base")events.push(e)}
  const {stats,solution}=solve(c,{upgrade,emit,afterDemand:true,...retain?{minKeep:16,guard:'frontier'}:{}})
  const t={f,events}

  return {...t,stats,solution}
}


const settings=[{"cache":"cold","shared":true},{"cache":"cold","shared":false},{"cache":"stale","shared":true},{"cache":"stale","shared":false},{"cache":"fresh","shared":true},{"cache":"fresh","shared":false},{"cache":"cold","shared":true,"latency":2,"rate":1024,"slots":4},{"cache":"cold","shared":true,"latency":80,"simpleSize":8192}]
const upgrades=[null,"","chromadb","supabase","langchain-experimental","langfuse","wrapt","langchain-community","langchain-core","httpx","opentelemetry-api","opentelemetry-exporter-otlp-proto-grpc","opentelemetry-exporter-otlp-proto-common","opentelemetry-proto","opentelemetry-instrumentation-fastapi","opentelemetry-instrumentation","opentelemetry-instrumentation-asgi","opentelemetry-semantic-conventions","opentelemetry-util-http","opentelemetry-sdk","unstructured-client","grpcio-tools","opentelemetry-exporter-otlp","opentelemetry-exporter-otlp-proto-http","realtime"]
const counts="attempts packages pairs searches conflicts jumps manual clauseVisits".split(" ")
const costs="modeledDemandMs modeledDrainedMs requests bytes simple unconsumed batches actions".split(" ")
const delta=(b,a)=>{if(a.length!==b.length)throw Error("column mismatch");return a.every((x,i)=>x===b[i])?0:b.map((x,i)=>x-a[i])}
const stripped=t=>({...t,events:t.events.filter(e=>e.event!=="sibling")})

function evaluate(c,tag,upgrade){
 const hint=traceCase(c,tag,upgrade,false),plain=stripped(hint),front=stripped(traceCase(c,tag,upgrade,true))
 if(!plain.solution || !front.solution)throw Error("unsolved "+tag)
 const different=Object.keys({...plain.solution,...front.solution})
   .filter(p=>plain.solution[p]!==front.solution[p]).map(p=>[p,plain.solution[p],front.solution[p]])
 const stockCache=replay(plain,"stock").keys
 const costsOf=r=>costs.map(k=>Array.isArray(r[k])?r[k].length:r[k])
 const modes=[[plain,"stock"],[plain,"resume"],[front,"stock"],[front,"resume"],[hint,"stock"],[plain,"stock",true],[front,"stock",true],[front,"resume",true]]
 const network=settings.map(({cache,...opt})=>{
   const options=cache==="cold"?opt:{...opt,primed:stockCache,revalidate:cache==="stale"}
   const run=([t,mode,distinct])=>costsOf(replay(t,mode,{...options,distinct}))
   const [base,...others]=modes.map(run)
   if(delta(run(modes[0]),base))throw Error("A/A mismatch")
   return [base,...others.map(row=>delta(row,base))]
 })
 const work=[plain,front].map(t=>counts.map(k=>t.stats[k]))
 return {tag,upgrade,work:[work[0],delta(work[1],work[0])],different,network}
}

function experiment(cases){
 return summarize(Object.entries(cases).flatMap(([tag,c])=>upgrades.map(upgrade=>evaluate(c,tag,upgrade))))
}
function summarize(rows) {
 const sum={}
 sum.cases=rows.length
 sum.selectedVersionChanges=rows.filter(r=>r.different.length).length
 sum.stockBackjumps=rows.filter(r=>r.work[0][5]).length
 sum.stockBatches=rows.filter(r=>r.network[0][0][6]).length
 const agg=(values)=>({less:values.filter(x=>x<0).length,more:values.filter(x=>x>0).length,
   min:Math.min(...values),max:Math.max(...values),sum:values.reduce((x,y)=>x+y,0)})
 sum.frontierWork=Object.fromEntries(counts.map((col,i)=>[col,agg(rows.map(r=>r.work[1]?.[i]??0))]))
 sum.network=settings.map((setting,i)=>{
   const vals=(v,col)=>rows.map(r=>r.network[i][v]?.[col]??0)
   const changes=v=>rows.filter(r=>r.network[i][v]).length
   return {setting,defer:changes(1),siblings:changes(4),
     deferBeyondFrontier:rows.filter(r=>String(r.network[i][3])!==String(r.network[i][2])).length,
     distinct:{requests:agg(vals(5,2)),modeledDrainedMs:agg(vals(5,1))},
     distinctFrontier:{requests:agg(vals(6,2)),modeledDrainedMs:agg(vals(6,1))},
     deferBeyondDistinctFrontier:rows.filter(r=>String(r.network[i][7])!==String(r.network[i][6])).length,
     frontier:{requests:agg(vals(2,2)),modeledDrainedMs:agg(vals(2,1)),
       pct:agg(rows.map(r=>{
         const [base,,front]=r.network[i]
         return base[1]?100*(front?.[1]??0)/base[1]:0
       })),baselineZero:rows.filter(r=>!r.network[i][0][1]).length}}
 })
 return {sum,counts,costs,settings,rows}
}
const read=file=>readFileSync(new URL(file,import.meta.url),"utf8")
export {stripped,settings,traceCase,replay,delta,read}

if(process.argv[1] && pathToFileURL(process.argv[1]).href===import.meta.url) {
  const results=experiment(unpack({pool:read("pool.jsonl"),index:read("index.json")}))
  console.log(process.argv[2]==="--summary"?JSON.stringify(results.sum,null,2):JSON.stringify(results))
}
