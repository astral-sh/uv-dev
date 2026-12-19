const solve = (function solve({names, pkgs, locked}, {
    lost = false, minKeep = Infinity, guard = false, preferences, upgrade = null, threshold = 5,
    repairsEnabled = true, maxWork = 5e6, log = () => {}, priority,
    highest = true, widen = true, audit = false, afterPropagation
} = {}) {
    const stats = Object.fromEntries(
        ("attempts searches propagations clauseVisits relations conflicts immediate " +
         "resolutions jumps manual short kept vetoes invalidations repairs interrupted collected probes wakes"
        ).split(" ").map(s => [s,0]));
    const full = pkgs.map(p => p.full), hist = names.map(() => []);
    const db = names.map(() => []), merged = names.map(() => new Map());
    const discovery = new Map([[0,0]]), rank = new Int8Array(names.length);
    rank[0] = 4;
    const byName = new Map(names.map((n,i)=>[n,i]));
    const group = names.map(n=>byName.get(n.split("[")[0]));
    const first = new Map([[0,0]]);
    const priorityScore = p => rank[group[p]]*1e12-first.get(group[p])*1e6-discovery.get(p);
    const sampled = new Set(), sampledPackages = new Set();
    const early = [], late = [], affected = names.map(() => 0), culprit = affected.slice();
    const epochs = [0], dirty = new Set(), heap = new Map();
    const repairs = new Set(), stack = [], pending = [];
    let level = 0, clock = 0, delayed = 0, barrier = 0, order = [], next = 0;

    function register(c) {
        for (const p of c.keys()) db[p].push(c);
        return c;
    }

    function record(p, c) {
        let binary = false;
        for (const q of c.keys()) {
            if (group[q] === group[p]) continue;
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
        log(["assign",p,term,cause?[...cause]:null]);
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
                    if (collect && cause && !(cause.get(p) & 1n)) {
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
        const score = p => priorityScore(p);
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
            log(["resolve",[...c]]);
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
        scan: while (stack.length || repairs.size || pending.length) {
            if (!stack.length && !repairs.size) {
                const [p,c] = pending.pop();
                if (!potential(p) || (c.epoch !== undefined && c.epoch === epochs[c.level]))
                    continue;
                ++stats.probes;
                if (relation(c) !== p) continue;
                ++stats.wakes; log(["wake",names[p], ...[...c.keys()].filter(x=>x!==p).map(q=>names[q])]);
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
        for (const p of early) {
            if (!p || rank[group[p]] === 2) continue;
            barrier = level;
            rank[group[p]] = 2;
        }
        for (const p of late) {
            if (!p || rank[group[p]] === 1 || rank[group[p]] === 2) continue;
            barrier = level;
            rank[group[p]] = 1;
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

    function choose() {
        for (const p of dirty) {
            if (!potential(p)) continue;
            const score = priority ? priority(p,domain(p),{affected,culprit}) : priorityScore(p)+discovery.get(p);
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

    function discoverNode(p,singleton) {
        const born=first.has(group[p]);
        if(!born) first.set(group[p],first.size);
        if(!discovery.has(p))discovery.set(p,discovery.size);
        if(singleton && rank[group[p]]<3){
            rank[group[p]]=3;
            if(born)barrier=level;
        }
    }
    function dependency(p,dependent,q,range) {
            const c = new Map([[p,dependent]]);
            if (q === p) {
                log(["index",p,q,String(range),String(dependent),"0"]);
                c.set(p,dependent & ~range);
                return register(c);
            }
            if (range) c.set(q,full[q] ^ range);
            if (!merged[p].has(q)) merged[p].set(q,new Map());
            const bucket = merged[p].get(q);
            const prev = bucket.get(range);
            log(["index",p,q,String(range),String(dependent),String(prev?.get(p)??0n)]);
            let combination = c;
            if (prev) {
                combination = new Map(c);
                combination.set(p,dependent | prev.get(p));
                for (const k of prev.keys()) db[k].splice(db[k].indexOf(prev),1);
            }
            bucket.set(range,register(combination));
            return c;
    }
    function discover(p,r) {
        for(const [q,range,single,base,baseRange] of r.deps){
            discoverNode(q,single);
            if(base!==undefined) {
                discoverNode(base,single);
                log(["index","begin",q,1]); dependency(q,range,base,baseRange);
            }
        }
        log(["index","begin",p,r.deps.length]); const incoming=r.deps.map(([q,range])=>dependency(p,widen?r.gap:r.bit,q,range));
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
        reprioritize();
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
        const prefer = preferences
            ? preferences(next, available)
            : upgrade !== null && names[group[next]] !== upgrade ? locked?.[next] : null;
        let r;
        if (prefer && available(prefer))
            r = prefer;
        else if (highest)
            r = pkgs[next].releases.find(available);
        else
            r = pkgs[next].releases.findLast(available);

        log(["query",next,r?[r.bit,...(sampled.has(r)?[]:[r.gap,r.deps])]:null,range.toString(16)]);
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
                record(next,reject);
                continue;
            }
        }
        assign(next,r.bit,null,r);
    }
});


module.exports={solve};
