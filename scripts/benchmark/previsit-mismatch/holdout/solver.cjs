// SPDX-License-Identifier: MPL-2.0
// Finite solver model adapted for request tracing. See SOURCES.md.
// Index format: {package: [[release, [[child, allowedReleasesOrNull, isPin]]]]}.
// This model collapses gaps to the finite release list. Bit 0 denotes absence.
function solve(index, policy={}, io=()=>{}) {
  const bit = v => 1n << BigInt(v);
  const mask = vs => vs.reduce((s,v) => s | bit(v), 0n);
  const all = Object.fromEntries(Object.entries(index).map(
    ([p,vs]) => [p, mask(vs.map(([v])=>v)) | 1n]));
  const name = p => p.split("[")[0], proxy = p => p.endsWith("]");
  const hist=new Map(), selected=new Map(), cached=new Map(), dirty=new Set();
  const rank=new Map(), names=new Map(), atoms=new Map();
  const terms=p=>hist.get(p)||[], domain=p=>terms(p).at(-1)?.set??all[p];
  const required=p=>!(domain(p)&1n), priority=p=>rank.get(name(p))||0;
  const LATE=policy.global?-1:1, ANCESTOR=2, EARLY=3, PIN=4;
  const register=(p,pin)=>{
    if(!names.has(name(p)))names.set(name(p),names.size);
    if(!atoms.has(p))atoms.set(p,atoms.size);
    if(pin)rank.set(name(p),PIN);
  };
  const decisions=[], attempts=[], events=[], loaded=new Set();
  let stamp=0, automatic=0, emptySearches=0, manual=0, conflicts=0, next="root", jumped=false;
  const visited = new Map();
  let order = [];
  function assign(p,t,cause=null) {
    if(!hist.has(p)) { hist.set(p,[]); order.push(p); }
    const set=domain(p)&t;
    if(!set)throw Error("Empty assignment");
    terms(p).push({set,cause,level:decisions.length,stamp:++stamp});
    if(required(p))dirty.add(p);
  }

  function undo(level) {
    jumped=true;
    const removed=new Map(decisions.splice(level));
    for(const p of removed.keys())selected.delete(p);
    for(const [p,xs] of hist) {
      if(xs[0].level>level){hist.delete(p);continue;}
      while(xs.at(-1).level>level){xs.pop();cached.delete(p);}
      if(required(p)&&!selected.has(p)&&!cached.has(p))dirty.add(p);
    }
    order = order.filter(p=>hist.has(p));
    return removed;
  }
  const incident=Object.fromEntries(Object.keys(index).map(p=>[p,[]]));
  function attach(c){for(const p of c.keys())incident[p].push(c);return c;}
  const depClauses=new Map();
  function addDep(p,x,q,allowed) {
    if(!allowed)return attach(new Map([[p,x]]));
    if(p===q)return attach(new Map([[p,x&~allowed]]));
    const key=JSON.stringify([p,q,String(allowed)]), old=depClauses.get(key);
    if(old) {
      x|=old.get(p);
      for(const n of [p,q])incident[n].splice(incident[n].indexOf(old),1);
    }
    const c=attach(new Map([[p,x],[q,all[q]&~allowed]]));
    c.parent=p; c.child=q; depClauses.set(key,c);
    return c;
  }
  // True for a conflict, a package ID for a unit clause, otherwise false.
  function relation(c,candidate,version) {
    let unit=null;
    for(const [p,t] of c) {
      const d=p===candidate?bit(version):domain(p);
      if(!(t&d))return false;
      if(d&~t){if(unit!==null)return false;unit=p;}
    }
    return unit??true;
  }
  const affected=new Map(), blamed=new Map(), promote=[], demote=[];
  function hit(counts,p,queue) {
    counts.set(p,(counts.get(p)||0)+1);
    if(counts.get(p)===(policy.threshold||5))queue.push(p);
  }
  function record(p,c) {
    const others=[...c.keys()].filter(q=>name(q)!==name(p));
    if(!others.length)return;
    conflicts++;
    for(const q of others)hit(blamed,q,demote);
    hit(affected,next,promote);
  }
  const satisfier=(p,t)=>terms(p).find(x=>!(x.set&~t));
  function analyze(initial) {
    let c=initial;
    while(c.size && !(c.size===1&&c.has("root"))) {
      const xs=[...c].map(([p,t])=>[p,satisfier(p,t)])
        .sort((a,b)=>b[1].stamp-a[1].stamp);
      const [p,x]=xs[0], cause=x.cause;
      const delta=cause?all[p]&~cause.get(p):x.set;
      const previous=satisfier(p,all[p]&~(delta&~c.get(p)));
      const level=Math.max(1,previous.level,xs[1]?.[1].level||0);
      if(level<x.level) {
        record(p,c);
        automatic++;
        undo(level);
        if(c!==initial)attach(c);
        assign(p,all[p]&~c.get(p),c);
        return p;
      }
      c=new Map(c);
      for(const [q,t] of cause) {
        const u=q===p ? c.get(q)|t : (c.get(q)??all[q])&t;
        if(u===all[q])c.delete(q);else c.set(q,u);
      }
      record(p,c);
    }
    return null;
  }
  function propagate() {
    let stack=[next];
    while(stack.length) {
      const p=stack.pop();
      for(const c of incident[p].slice().reverse()) {
        const r=relation(c);
        if(r===true) {
          const pivot=analyze(c);
          if(pivot===null)return false;
          stack=[pivot];break;
        }
        if(r!==false) {
          assign(r,all[r]&~c.get(r),c);
          if(!stack.includes(r))stack.push(r);
        }
      }
    }
    return true;
  }

  function activationPath(removed) {
    if(!policy.path||required(next))return [];
    const queue=[[next,domain(next)&~1n,[]]], seen=new Set([next]);
    for(const [child,range,path] of queue) for(const c of incident[child]) {
      const p=c.parent;
      if(c.child!==child||seen.has(p)||priority(p)===LATE)continue;
      const d=domain(p), feasible=d&c.get(p);
      if(policy.manualOnly) {
        if(!removed.has(p)||!(c.get(p)&bit(removed.get(p))))continue;
        if(removed.has(child)&&(c.get(child)&bit(removed.get(child))))continue;
      } else {
        if(!(range&~c.get(child))||!feasible)continue;
        if(policy.broad?selected.has(p):!(d&(d-1n)))continue;
      }
      seen.add(p);
      const steps=[p,...path];
      if(required(p))return steps;
      queue.push([p,feasible,steps]);
    }
    return [];
  }
  function schedule() {
    for(const p of promote.splice(0)) if(p!=="root")rank.set(name(p),EARLY);
    for(const p of demote.splice(0)) {
      if(p==="root"||priority(p)===LATE||priority(p)===EARLY)continue;
      rank.set(name(p),LATE);
      const paired=priority(next)===EARLY;
      let i=decisions.findIndex(([q])=>q===p);
      if(policy.proxy&&(paired||policy.broad)) {
        const j=decisions.findIndex(([q])=>name(q)===name(p));
        if(j>0&&(policy.broad||proxy(decisions[j][0])))i=j;
      }
      const target=decisions[i]?.[0], removed=i>0?undo(i):new Map();
      removed.delete(target);
      if(i>0)manual++;
      const path=paired && (i>0||!policy.manualOnly)?activationPath(removed):[];
      for(const q of path)if(!priority(q))rank.set(name(q),ANCESTOR);
      events.push({affected:next,culprit:p,target,path});
    }
  }
  function pick() {
    for(const p of dirty) if(required(p)&&!selected.has(p))
      cached.set(p,[-priority(p),names.get(name(p)),atoms.get(p)]);
    dirty.clear();
    const byPriority=([,a],[,b])=>a[0]-b[0]||a[1]-b[1]||a[2]-b[2];
    for(const [p] of [...cached].sort(byPriority)) {
      cached.delete(p);
      if(required(p)&&!selected.has(p))return p;
    }
    return null;
  }
  const result=ok=>({
    solution:ok?Object.fromEntries(selected):null,
    searches:attempts.length+emptySearches, emptySearches, pairs:loaded.size,
    automatic, manual, conflicts, events, attempts,
  });
  register("root");
  attach(new Map([["root",1n]]));
  while(attempts.length<50000) {
    if(!propagate())return result(false);
    if (order.some((p,i) => (i < decisions.length) !== selected.has(p))) throw Error("bad trail");
    for (const p of order.slice(decisions.length)) {
      if (p === "root" || name(p) !== p || !required(p) ||
          terms(p).at(-1).level !== decisions.length || visited.get(p) === domain(p)) continue;
      const range = domain(p);
      visited.set(p, range);
      const allowed = ([v,ds]) => ds && (range & bit(v));
      const guess = index[p].find(row => row[0] === policy.prefer?.[p] && allowed(row))
          ?? (policy.lowest ? index[p].find(allowed) : index[p].findLast(allowed));
      io({p, v: guess?.[0], range, pre: true});
    }
    schedule(); next=pick();
    if(next===null)return result(true);
    const vs=index[next].filter(([v,ds])=>ds && domain(next)&bit(v))
      .sort(([a],[b])=>policy.lowest?a-b:b-a);
    if(!vs.length) {
      io({p: next});
      emptySearches++;
      attach(new Map([[next,domain(next)]]));
      continue;
    }
    const [v,ds]=vs.find(([v])=>v===policy.prefer?.[next])||vs[0];
    const key=next+"@"+v;
    io({p: next, v, range: domain(next), fixed: terms(next).findLast(t=>t.level<=1)?.set,
      deps: loaded.has(key) ? [] : ds, proxy: proxy(next), payload: next.endsWith("#extra")});
    attempts.push(key);
    if(!loaded.has(key)) {
      loaded.add(key);
      const edges=ds.map(([q,vs,pin])=>{
        const s=vs?mask(vs):all[q]&~1n;
        register(q,pin);
        if(proxy(q)){register(name(q),pin);addDep(q,s,name(q),s);}
        return [q,s];
      });
      let from=bit(v);
      if(policy.widen!==false && next!=="root") {
        const present=index[next].filter(([,ds])=>ds).map(([v])=>v);
        const i=present.indexOf(v), lo=(present[i-1]??0)+1,
          hi=present[i+1]??(index[next].length+1);
        from=(bit(hi)-1n)^(bit(lo)-1n);
      }
      const added=edges.map(([q,s])=>addDep(next,from,q,s));
      const c=jumped&&added.find(c=>relation(c,next,v)===true);
      if(c){record(next,c);continue;}
    }
    selected.set(next,v);
    const i = order.indexOf(next), j = decisions.length;
    [order[i], order[j]] = [order[j], order[i]];
    decisions.push([next,v]); assign(next,bit(v));
  }
  throw Error("Exceeded model iteration budget");
}

// Restricted to final numeric wheel releases and specifiers in this fixture.
function prepare(packageData, {minimum={"dandi":"0.24","selenium":"4","requests":"2.20","zarr-checksum":"0","boto3":"1.24","botocore":"1.27","s3transfer":"0.5","urllib3":"1.21.1"}, python="3.11.0", roots=["dandi>=0.24.0","selenium"], expanded=true,gaps=false}={}) {
  function compare(a,b) {
    const x=a.split(".").map(Number), y=b.split(".").map(Number);
    for(let i=0;i<Math.max(x.length,y.length);i++)
      if((x[i]||0)!==(y[i]||0))return (x[i]||0)-(y[i]||0);
    return 0;
  }
  function predicate(s) {
    const tests=s.replace(/[()\s]/g,"").split(",").filter(Boolean).map(part=>{
      const [,op,r,suffix=""]=part.match(
        /^(==|!=|>=|<=|>|<|~=)(\d+(?:\.\d+)*)(\.\*|(?:a|b|rc)\.?\d+)?$/);
      const k=r.split(".").length;
      const prefix=(v,k)=>v.split(".").slice(0,k).join(".");
      return v=>{
        const c=compare(suffix===".*"?prefix(v,k):v,r)||(suffix&&suffix!==".*"?1:0);
        switch(op) {
          case "==": return c===0;
          case "!=": return c!==0;
          case ">=": return c>=0;
          case "<=": return c<=0;
          case ">": return c>0;
          case "<": return c<0;
          case "~=": return c>=0 && prefix(v,k-1)===prefix(r,k-1);
        }
      };
    });
    return v=>tests.every(f=>f(v));
  }
  function wheels(p) {
    const data=packageData(p), keep=new Map();
    for(const tag of ["py2.py3","py3"]) {
      const releases=data[tag]||{};
      for(const [v,files] of Object.entries(releases)) {
        if(!/^\d+(\.\d+)*$/.test(v)||compare(v,minimum[p])<0)continue;
        let [,md]=Object.entries(files).find(([f])=>f.endsWith("-none-any.whl"))||[];
        while(typeof md==="string") {
          const [version,file]=md.split("@");
          md=releases[version][file];
        }
        if(md&&predicate(md.requires_python||"")(python))keep.set(v,md.requires_dist||[]);
      }
    }
    return [...keep].sort(([a],[b])=>compare(a,b));
  }
  function active(marker) {
    if(!marker)return true;
    if(/^extra\s*==/.test(marker))return false;
    if(!marker.startsWith("python_version"))throw Error(marker);
    return predicate(marker.slice(14).replace(/['"\s]/g,""))(python.split(".").slice(0,2).join("."));
  }
  const releases=Object.fromEntries(Object.keys(minimum).map(p=>[p,wheels(p)]));
  if(gaps) {
    const bounds=Object.fromEntries(Object.keys(minimum).map(p=>[
      p,new Set(["0","99999",...releases[p].map(([v])=>v)])
    ]));
    const requirements=roots.concat(Object.values(releases).flatMap(xs=>xs.flatMap(x=>x[1])));
    for(const req of requirements) {
      const [,n,spec]=req.match(/^([\w.-]+)\s*(?:\[[^\]]+\])?([^;]*)/);
      const p=n.toLowerCase().replace(/[-_.]+/g,"-");
      if(bounds[p])for(const [v] of spec.matchAll(/\d+(?:\.\d+)*/g))bounds[p].add(v);
    }
    for(const [p,points] of Object.entries(bounds)) {
      const canon=v=>v.replace(/(\.0)+$/,"");
      const byVersion=new Map(releases[p].map(r=>[canon(r[0]),r]));
      for(const b of points)for(const v of [b,b+".0.0.0.1"])
        if(!byVersion.has(canon(v)))byVersion.set(canon(v),[v,null]);
      releases[p]=[...byVersion.values()].sort(([a],[b])=>compare(a,b));
    }
  }
  const index={}, extras=new Map(), keep={}, ranges=new Map();
  function edges(requirements,retained=[]) {
    const out=[];
    for(const s of requirements) {
      const [req,marker]=s.split(";");
      const [,raw,x,spec]=req.match(/^([\w.-]+)\s*(?:\[([^\]]+)\])?(.*)$/);
      const p=raw.toLowerCase().replace(/[-_.]+/g,"-");
      if(!Object.hasOwn(releases,p)||!active(marker?.trim()))continue;
      retained.push(req.trim());
      const key=p+spec;
      if(!ranges.has(key)) {
        const test=predicate(spec);
        ranges.set(key,releases[p].flatMap(([v],i)=>test(v)?[i+1]:[]));
      }
      for(const extra of x?x.split(/\s*,\s*/):[""]) {
        const id=extra?p+"["+extra+"]":p;
        if(extra)extras.set(id,[p,extra]);
        out.push([id,ranges.get(key),spec.includes("==")]);
      }
    }
    return out;
  }
  index.root=[[1,edges(roots)]];
  for(const [p,xs] of Object.entries(releases)) {
    keep[p]=[];
    index[p]=xs.map(([v,reqs],i)=>{
      if(!reqs)return [i+1,null];
      const kept=[];
      keep[p].push([v,kept]);
      return [i+1,edges(reqs,kept)];
    });
  }
  for(const [id,[base,extra]] of extras) {
    const payload=id+"#extra";
    if(expanded)index[payload]=releases[base].map(([,reqs],i)=>[i+1,reqs&&edges(reqs.flatMap(s=>{
      const [req,marker]=s.split(";");
      return marker?.trim().match(/^extra\s*==\s*["']([^"']+)["']$/)?.[1]===extra?[req]:[];
    }))]);
    index[id]=index[base].map(([v,ds])=>[v,ds&&[
      [base,[v],true], ...(expanded?[[payload,[v],true]]:[]),
    ]]);
  }
  const unconditional = {};
  for (const [p,rs] of Object.entries(releases)) {
    unconditional[p] = rs.map(([,reqs]) =>
      reqs && edges(reqs.slice(0,128).filter(req=>!req.includes(";"))));
  }
  return {index, releases, unconditional};
}
function valid(index,solution) {
  if(!solution)return false;
  const reachable=new Set(["root"]);
  for(const p of reachable) {
    const release=index[p].find(([v])=>solution[p]===v);
    if(!release)return false;
    for(const [q,vs] of release[1]) {
      if(vs&&!vs.includes(solution[q]))return false;
      reachable.add(q);
    }
  }
  return reachable.size===Object.keys(solution).length;
}

module.exports = {solve, prepare, valid};
