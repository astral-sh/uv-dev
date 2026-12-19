import {readFileSync} from "node:fs";

const input = JSON.parse(readFileSync(new URL("./inputs.json", import.meta.url)));

function simulate({ rounds = 41, shape = [1, 1], slots = 50, latency = 50, noise = 0, stride = 1, stock = false, missBudget = 8, reserve = 0, decision = 0.25, hintCost = 0,
    policy = "original", historySize = 16, gateCost = 0, reportCost = 0,
    cached = () => false, listingLength = Infinity, size = () => 0,
    rate = Infinity, disk = 0.05, prelude = false, debug, observeCache,
    tail = 0, visitCost = 0, historySeed = [] }) {
    // Each round walks the levels from root to leaf. All packages on a
    // level are pre-visited together before any are decided. The head
    // has an open range. Deeper packages are pinned by their parents.
    let t = 0, requests = 0, hints = 0, promotions = 0, extraCpu = 0;
    const free = Array(slots).fill(0), packages = new Map();
    let unclaimed = 0, requiredEnd = 0;
    const delay = (p, v) => typeof latency === "number" ? latency : latency(p, v);
    const history = new Set(historySeed);
    let lookups = 0, comparisons = 0;
    function observed(p) {
        if (history.size) {
            lookups++;
            const keys = Array.from(history);
            for (let i = keys.length - 1; i >= 0; i--) {
                comparisons++;
                if (keys[i] === p) return true;
            }
        }
        return false;
    }
    // A min-heap of response completions. The solver cannot observe a cache
    // miss until the origin body has arrived and passed validation.
    const completions = [], transfers = [], all = [];
    const less = (a,b) => a.end < b.end || (a.end === b.end && a.seq < b.seq);
    function started(event) {
        event.seq = transfers.length;
        transfers.push(event);
        if (policy === "original" || stock) return;
        let i = completions.length;
        while (i && less(event,completions[(i-1)>>1])) {
            const parent = (i-1)>>1;
            completions[i] = completions[parent];
            i = parent;
        }
        completions[i] = event;
    }
    function consume() {
        const {p} = completions[0], last = completions.pop();
        history.delete(p);
        history.add(p);
        if (history.size > historySize) history.delete(history.values().next().value);
        if (completions.length) {
            let i = 0;
            while (2*i+1 < completions.length) {
                let j = 2*i+1;
                if (j+1 < completions.length && less(completions[j+1],completions[j])) j++;
                if (!less(completions[j],last)) break;
                completions[i] = completions[j];
                i = j;
            }
            completions[i] = last;
        }
    }
    function state(p) {
        if (!packages.has(p)) packages.set(p, { gets: new Map(), tried: new Set(), refill: null, batch: 0 });
        return packages.get(p);
    }
    function send(p, v, optional = false, startup = false) {
        if (p >= 0 && v >= listingLength) return;
        const s = state(p);
        let request = s.gets.get(v);
        if (!request) {
            if (optional && (unclaimed >= missBudget - (startup ? reserve : 0)
                || free.filter(x => x <= t).length < 2)) return;
            const slot = free.indexOf(Math.min(...free));
            const start = Math.max(t, free[slot]);
            const local = cached(p,v);
            if (local) {
                free[slot] = start + disk;
            } else {
                const end = start + delay(p,v) + size(p,v) / rate;
                // Sensitivity bound, in ms added to each slot holding a
                // validated network result. This is not measured CPU time.
                free[slot] = end + (stock || policy === "original" ? 0 : reportCost);
            }
            requests++;
            request = {p,v,slot,start,end:free[slot],optional,bytes:size(p,v)};
            all.push(request);
            if (!local) started(request);
            s.gets.set(v, request);
            if (optional) { unclaimed++; hints++; }
        }
        if (!optional) {
            if (request.optional) { unclaimed--; promotions++; request.optional = false; }
            requiredEnd = Math.max(requiredEnd, request.end);
        }
        return request.end;
    }
    function visit(p, v, pinned) {
        const s = state(p), n = s.tried.size;
        const end = send(p, v);
        if (!stock) { t += visitCost; extraCpu += visitCost; }
        if (end === undefined) throw Error("demand outside catalog");
        if (n >= 5 && (s.batch < 5 || n >= 10 && s.batch < 10 || n >= 20 && (s.batch < 20 || n - s.batch >= 20))) {
            s.batch = n;
            const tail = Math.min(listingLength-1, v + Math.min(n, 50) - 1 - Number(pinned));
            for (let i = v; i <= tail; i++) send(p, i);
            s.refill = n < 40 ? tail : null;
        } else if (!stock) {
            const refill = n < 40 && s.refill === v;
            const startup = policy !== "refills" && !s.tried.has(v) &&
                (n === 1 || (policy === "delayed" && n >= 2 && n < 5 && s.refill === null));
            if (refill || startup) {
                if (policy !== "original") {
                    t += gateCost;
                    extraCpu += gateCost;
                    while (completions.length && completions[0].end <= t) consume();
                }
                const allowed = policy === "original" ||
                    (policy === "any" ? history.size > 0 : observed(p));
                debug?.({p,v,n,t,refill,allowed,history:[...history],transfers});
                if (allowed) {
                    t += hintCost;
                    extraCpu += hintCost;
                    s.refill = v + 1 < listingLength ? v + 1 : null;
                    send(p, v + 1, true, !refill);
                } else if (history.size) s.refill = null;
            }
        }
        s.tried.add(v);
        t = Math.max(t, end) + decision;
    }
    // Unrelated short walks preceding the main chain. Each ends after
    // two distinct choices. An admitted startup prediction is unused.
    if (prelude) visit(-10000, 0, false);
    for (let i = 0; i < noise; i++) {
        visit(-1 - i, 0, false);
        visit(-1 - i, 1, false);
    }
    const mainStart = t;
    for (let i = 0; i < rounds; i++) {
        let p = 0;
        for (let level = 0; level < shape.length; level++) {
            const version = level === 0 ? i : i * stride;
            for (let j = 0; j < shape[level]; j++) send(p + j, version);
            for (let j = 0; j < shape[level]; j++) visit(p++, version, level > 0);
        }
    }
    t += tail;
    // Close optional receivers as soon as the solver returns. Their slots
    // can then drain ordinary work that was still queued.
    const ready = Array(slots).fill(t), pending = [];
    for (const r of all) {
        if (r.optional || r.end <= t) continue;
        if (r.start > t) pending.push(r);
        else ready[r.slot] = r.end;
    }
    for (const r of pending) {
        const slot = ready.indexOf(Math.min(...ready));
        ready[slot] += r.end - r.start;
        r.end = ready[slot];
    }
    const ms = Math.max(...ready);
    if (ms > Math.max(t,requiredEnd) + 1e-7) throw Error("slower drain after cancellation");

    const completed = transfers.filter(r => !r.optional || r.end <= t);
    for (const {p,v} of completed) observeCache?.(p,v);
    let writes = 0, evictions = 0;
    if (!stock && policy !== "original" && policy !== "any") {
        const keys = [...historySeed];
        for (const {p} of completed.sort((a,b) => a.end-b.end || a.seq-b.seq)) {
            writes++;
            const i = keys.lastIndexOf(p);
            comparisons += i < 0 ? keys.length : keys.length - i;
            if (i >= 0) keys.splice(i,1);
            else if (keys.length === historySize) { keys.shift(); evictions++; }
            keys.push(p);
        }
    }
    let bytes = 0;
    for (const {p,v,start,optional,bytes:n} of transfers) {
        const headers = start + delay(p,v);
        if (!optional || t >= headers + n / rate) bytes += n;
        else if (t > headers) bytes += 65536 * Math.floor((t - headers) * rate / 65536);
    }
    return {ms, main: ms - mainStart, requests, hints, promotions, unclaimed, extraCpu,
        originRequests:transfers.length, originBytes:bytes,
        sensor:{writes, lookups, comparisons, evictions}};
}
const sizes = input.boto3.map(x => x.size);
const common = {shape:[1], rounds:61, slots:16, latency:20,
    rate:4*1024*1024/1000, size:(p,v)=>p < 0 ? 4096 : sizes[v],
    listingLength:sizes.length, reserve:2, hintCost:0.02, gateCost:0.001, reportCost:0.002};
function matrix(opts) {
    return Object.fromEntries(["stock","original","any","gated","delayed","refills"].map(
        policy=>[policy, simulate({...common,...opts,policy,stock:policy==="stock"})]));
}

const dag = input.dagsterAws.map(x => x.size);
const scenarios = {
    cold:{},
    prime:{cached:()=>true},
    attained:{cached:(p,v)=>v < 61},
    warmNoise:{noise:12, prelude:true, cached:(p,v)=>p !== -10000 && p<0 && v<2},
    warmThenCold:{cached:(p,v)=>v < 2},
    coldThenWarm:{cached:(p,v)=>v >= 2 && v < 61},
    alternating:{cached:(p,v)=>!(v%2)},
    shortWarm:{rounds:2, cached:(p,v)=>v<2},
    shortCold:{rounds:2},
    hotForks:{shape:[1,8],noise:3,cached:(p,v)=>p<=0},
    wide:{shape:[20],rounds:10},
    irregular:{shape:[1,4],rounds:30,slots:4,stride:3},
    dagsterFirstFive:{rounds:5, size:(_,v)=>dag[v], listingLength:6, tail:25},
    dagsterGcpPin:{rounds:1, size:()=>input.dagsterPandas[0].size, listingLength:1},
    coldOrdinary:{rounds:1, shape:[512]},
    staleHint:{rounds:2, cached:(p,v)=>v<2, historySeed:[0], tail:25}
};
const samples = Object.fromEntries(Object.entries(scenarios).map(([k,opts])=>[k,matrix(opts)]));
function primed(opts) {
    const cached = new Set();
    const id = (p,v) => p+"/"+v;
    simulate({...common,...opts,stock:true,cached:()=>false,observeCache:(...a)=>cached.add(id(...a))});
    const rows = matrix({...opts,historySeed:[],cached:(...a)=>cached.has(id(...a))});
    if (rows.stock.originRequests || rows.delayed.originRequests || rows.delayed.sensor.writes) {
        throw Error("stock-primed traffic");
    }
    return {cacheEntries:cached.size,rows};
}
const stockPrimed = Object.fromEntries(["cold","irregular","dagsterFirstFive","coldOrdinary"]
    .map(k=>[k,primed(scenarios[k])]));

// Use a sorted-list implementation to check the completion heap and
// admission decisions. In particular, an in-flight miss gives no credit.
function validate() {
    let seed = 932718, decisions = 0, runs = 0, different = 0;
    const random = a => a[Math.floor(((seed = (Math.imul(seed,1664525) + 1013904223) >>> 0)
        / 4294967296) * a.length)];
    for (let i=0; i<1024; i++) {
        const historySize = random([1,2,4,16]);
        const fraction = random([0,1,2,3,4]);
        const opts = {...common, historySize,
            cached:(p,v)=>((7919*p+97*v+100003)&3) < fraction,
            size:(p,v)=>1024*((Math.abs(73*p+43*v)%214)+1),
            latency:(p,v)=>1+Math.abs(107*p+37*v)%41,
            shape:random([[1],[1,1],[4],[1,4],[4,8]]),
            rounds:random([1,2,3,4,7,12,20]), noise:random([0,1,8]),
            slots:random([1,2,4,8,16]), stride:random([1,2,4]), prelude:true};
        const oracle = ({p,t,allowed,history,transfers}) => {
            decisions++;
            const finished = transfers.filter(e=>e.end<=t)
                .sort((a,b)=>a.end-b.end || a.seq-b.seq).map(e=>e.p);
            const keys = [...new Set(finished.reverse())].slice(0,historySize).reverse();
            if (keys.join() !== history.join() || keys.includes(p) !== allowed) {
                throw Error("history differed");
            }
        };
        const a = simulate({...opts,stock:true});
        for (const policy of ["original","gated","delayed"]) {
            const b = simulate({...opts,policy,debug:policy==="original"?undefined:oracle});
            if (b.requests-a.requests !== b.unclaimed || b.unclaimed>8 ||
                b.originRequests-a.originRequests>b.unclaimed || b.originBytes<a.originBytes ||
                b.originRequests<a.originRequests || !(b.ms>0)) throw Error("budget or lost request");
            if (fraction===4 && policy!=="original" && (b.hints||b.sensor.lookups||b.sensor.writes)) {
                throw Error("speculation on fully warm input");
            }
            runs++;
            if (Math.abs(b.ms-a.ms)>0.001) different++;
        }
    }
    if (!decisions || !different) throw Error("ineffective test");
    return {runs,decisions,different,initialSeed:932718};
}

// Vary link and CPU assumptions separately. Report the worst observed
// deltas as well as the best. Positive deltas favor stock.
function sensitivity() {
    const samples = {};
    for (const key of ["cold","warmNoise","irregular","coldOrdinary","dagsterFirstFive"]) {
        const rows = [];
        for (const latency of [1,20,80])
        for (const ratio of [0.25,1])
        for (const cost of [0,0.002,0.02,0.2])
        for (const historySize of [1,4,16,32]) {
            const scenario = scenarios[key];
            const opts = {...common,...scenario,latency,historySize,
                reportCost:cost, gateCost:cost/2, visitCost:cost/4};
            const size = opts.size;
            opts.size = (p,v) => Math.ceil(ratio*size(p,v));
            const stock = simulate({...opts,stock:true});
            const candidate = simulate({...opts,policy:"delayed"});
            rows.push({latency,ratio,cost,historySize,ms:candidate.ms-stock.ms});
        }
        rows.sort((a,b)=>a.ms-b.ms);
        samples[key] = {count:rows.length,best:rows[0],
            improvements:rows.filter(x=>x.ms < -1e-6).length,worst:rows.at(-1)};
    }
    return samples;
}

console.log(JSON.stringify({validation:validate(),sensitivity:sensitivity(),samples,stockPrimed},null,2));
