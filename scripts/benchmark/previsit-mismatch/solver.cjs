// SPDX-License-Identifier: MPL-2.0
// Finite solver model adapted for request tracing. See SOURCES.md.
"use strict";
const solve = (function solve({names, pkgs, locked}, {
    lost = false, wake = false, factor = false, minKeep = Infinity, guard = false, upgrade = null, threshold = 5,
    repairsEnabled = true, maxWork = 5e6, log = () => {}, priority,
    highest = true, widen = true, audit = false, afterPropagation, events = []
} = {}) {
    const stats = Object.fromEntries(
        ("attempts searches propagations clauseVisits relations conflicts immediate " +
         "resolutions jumps manual short kept vetoes invalidations repairs interrupted collected lostChecks wakes"
        ).split(" ").map(s => [s,0]));
    const visited = new Map();
    const full = pkgs.map(p => p.full), hist = names.map(() => []);
    const db = names.map(() => []), merged = names.map(() => new Map());
    const discovery = new Map([[0,0]]), rank = new Int8Array(names.length);
    rank[0] = 4;
    const sampled = new Set(), sampledPackages = new Set();
    const early = [], late = [], affected = names.map(() => 0), culprit = affected.slice();
    const epochs = [0], dirty = new Set(), heap = new Map();
    const repairs = new Set(), stack = [], pending = [];
    let level = 0, clock = 0, delayed = 0, barrier = 0, order = [], next = 0;

    function register(c) {
        for (const p of c.keys()) db[p].push(c);
        return c;
    }

    function record(p, c, direct=false) {
        let binary = false;
        for (const q of c.keys()) {
            if (q === p) continue;
            binary = true;
            if (++culprit[q] === threshold) late.push([q,p,c,direct]);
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
                const collect = lost && hist[p][0].level <= to;
                do {
                    const {cause} = hist[p].pop();
                    if (collect && cause && !(cause.get(p)&1n)) {
                        pending.push([p,cause]);
                        ++stats.collected;
                    }
                } while (last(p)?.level > to);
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

    Object.assign(stats,{probes:[0,0],maxWidth:0,termsAnalyzed:0,proofTerms:0,rewrites:0});
    const sub=(a,b)=>!(a&~b),assert=ok=>{if(!ok)throw Error("proof mismatch")};
    function crosscheck(c,pivot,level) {
    function hit(a,n,t,mode){
      const before=j=>{stats.probes[mode]++; return !sub(a[j].domain,t)};
      let i=0;
      if(!n)return i;
      while(n>1){let d=n>>1;if(before(i+d))i+=d;n-=d}
      return i+Number(before(i));
    }
    const len=a=>a.length-Number(a.at(-1).cause==null);
    let best,u,index,target,prev=1;
    for(const [p,t] of c) {
      const a=hist[p],upper=last(p).level;
      hit(a,len(a),t,0);
      if(best&&upper<=prev&&upper<best.level)continue;
      const k=hit(a,len(a),t,1);
      if(!best||a[k].clock>best.clock) {
        prev=Math.max(prev,best?.level??1);best=a[k];index=k;u=t;target=p;
      } else prev=Math.max(prev,a[k].level);
    }
    assert(best===pivot);
    const a=hist[target],t=u|(~best.term);
    hit(a,len(a),t,0);
    prev=Math.max(prev,a[0].level);
    if(best.cause&&index>0&&a[index-1].level>prev)prev=Math.max(prev,a[hit(a,index-1,t,1)].level);
    assert(prev===level);
  }
    function resolve(c) {
        let changed=false,recent;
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
            stats.maxWidth=Math.max(stats.maxWidth,c.size);stats.termsAnalyzed+=c.size;
            crosscheck(c,latest,prev);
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
            let cause=latest.cause;
            const [first,second]=hist[p];
            if (factor && c.size>2 && second===latest && first.cause?.size===2
                && cause.size<=2 && (latest.term&~c.get(p))) {
                const other=[...first.cause.keys()].find(q=>q!==p);
                if(recent===other || c.has(other) || cause.has(other)){
                    cause=new Map(cause);
                    cause.set(p,cause.get(p)|first.cause.get(p));
                    cause.set(other,first.cause.get(other)&(cause.get(other)??full[other]));
                    assert((c.get(p)|cause.get(p))===full[p]);
                    stats.proofTerms+=cause.size;stats.rewrites++;
                }
                recent=other;
            }
            const out = new Map(c);
            out.delete(p);
            for (const [q,t] of cause)
                if (q !== p) out.set(q,t & (out.get(q) ?? full[q]));
            const pivot = cause.get(p) | c.get(p);
            if (pivot !== full[p]) out.set(p,pivot);
            stats.proofTerms+=out.size;
            record(p,out);
            c = out;
            changed = true;
        }
    }

    function propagate() {
        stack.push(next);
        scan: while (stack.length || repairs.size || pending.length) {
            if (!stack.length && !repairs.size) {
                const [p,c] = pending.pop();
                if (!potential(p) || (c.epoch !== undefined && c.epoch === epochs[c.level]))
                    continue;
                ++stats.lostChecks;
                if (relation(c) !== p) continue;
                ++stats.wakes;
                stack.push(p);
            }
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
        let requested;
        for (const p of early) {
            if (!p || rank[p] === 2) continue;
            barrier = level;
            rank[p] = 2;
        }
        for (const [p,owner,clause,direct] of late) {
            if (!p || rank[p] === 1 || rank[p] === 2) continue;
            barrier = level;
            rank[p] = 1;
            if (manual(p)){
              requested = wake==="direct"?direct&&potential(owner)?owner:undefined
                      : wake==="current"?domain(next)&1n?undefined:next
                      : wake==="culprit"?p:
                potential(owner)&&(wake!=="strict"||relation(clause)===owner) ? owner : undefined;
            }
        }
        early.length = late.length = 0;
        return requested;
    }

    function manual(p) {
        const entry = last(p);
        if (entry && !entry.cause) {
            ++stats.manual;log(["manual", names[p]]);
            backtrack(entry.level-1);return true;
        }
    }

    function choose() {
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
        for (let i = level; i < order.length; i++) {
            const p = order[i], m = domain(p);
            if (!p || last(p).level !== level || !potential(p) || visited.get(p) === m) continue;
            visited.set(p,m);
            const r = upgrade !== null && names[p] !== upgrade && ((locked?.[p]?.bit ?? 0n) & m)
                    ? locked[p] : pkgs[p].releases.find(r => r.bit & m);
            events.push({p,r,pre:true,range:m,fixed:hist[p].findLast(e=>e.level<=1)?.domain});
        }
        const again=reprioritize();
        if (wake && again !== undefined) { next=again; continue; }
        if (repairs.size) continue;
        if (afterPropagation) {
            afterPropagation({level,manual,hist,stats,db,repairs});
            if (repairs.size) continue;
        }

        next = choose();
        if (next === undefined) return finish(true);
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

        events.push({p:next,r,range,fixed:hist[next].findLast(e => e.level <= 1)?.domain,
            deps:r && !sampled.has(r) ? r.deps : []});
        if (!r) {
            register(new Map([[next,range]]));
            continue;
        }
        ++stats.attempts;
        log(["try",names[next],r.v]);
        if (!sampled.has(r)) {
            sampled.add(r);
            sampledPackages.add(next);
            const reject = discover(next,r);
            if (reject) {
                ++stats.immediate;
                record(next,reject,true);
                continue;
            }
        }
        assign(next,r.bit,null,r);
    }
});

module.exports = {solve};
