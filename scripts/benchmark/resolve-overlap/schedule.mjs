function simulate({ rounds = 41, shape = [1, 1], slots = 50, latency = 50, noise = 0, stride = 1, stock = false, missBudget = 8, reserve = 0, decision = 0.25, hintCost = 0 }) {
    // Each round walks the levels from root to leaf. All packages on a
    // level are pre-visited together before any are decided. The head
    // has an open range. Deeper packages are pinned by their parents.
    let t = 0, requests = 0, hints = 0, promotions = 0, extraCpu = 0;
    const free = Array(slots).fill(0), packages = new Map();
    let unclaimed = 0, requiredEnd = 0;
    const delay = (p, v) => typeof latency === "number" ? latency : latency(p, v);
    function state(p) {
        if (!packages.has(p)) packages.set(p, { gets: new Map(), tried: new Set(), refill: null, batch: 0 });
        return packages.get(p);
    }
    function send(p, v, optional = false, startup = false) {
        const s = state(p);
        let request = s.gets.get(v);
        if (!request) {
            if (optional && (unclaimed >= missBudget - (startup ? reserve : 0)
                || free.filter(x => x <= t).length < 2)) return;
            const slot = free.indexOf(Math.min(...free));
            free[slot] = Math.max(t, free[slot]) + delay(p, v);
            requests++;
            request = { end: free[slot], optional };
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
        if (n >= 5 && (s.batch < 5 || n >= 10 && s.batch < 10 || n >= 20 && (s.batch < 20 || n - s.batch >= 20))) {
            s.batch = n;
            const tail = v + Math.min(n, 50) - 1 - Number(pinned);
            for (let i = v; i <= tail; i++) send(p, i);
            s.refill = n < 40 ? tail : null;
        } else if (!stock && (n === 1 && !s.tried.has(v) || n < 40 && s.refill === v)) {
            t += hintCost;
            extraCpu += hintCost;
            s.refill = v + 1;
            send(p, v + 1, true, n === 1);
        }
        s.tried.add(v);
        t = Math.max(t, end) + decision;
    }
    // Unrelated short walks preceding the main chain. Each ends after
    // two distinct choices and leaves an unused startup prediction.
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
    const ms = Math.max(t, requiredEnd);
    return {ms, main: ms - mainStart, requests, hints, promotions, unclaimed, extraCpu};
}

function screen() {
    const compare = opts => {
        const stock = simulate({...opts, stock: true});
        const candidate = simulate({...opts, reserve: 2});
        if (candidate.requests - stock.requests !== candidate.unclaimed ||
            candidate.unclaimed > 8 || (opts.slots === 1 && candidate.hints))
            throw Error("request budget");
        return {stock, candidate};
    };
    const samples = {};
    for (const [name, opts] of Object.entries({
        open: {shape: [1]},
        twoLevel: {shape: [1, 1]},
        allKnown: {shape: [4]},
        fanOut: {shape: [1, 3]},
        deep: {shape: [1, 1, 1, 1]},
        short: {rounds: 2},
        serialized: {slots: 1},
        irregular: {rounds: 89, shape: [1, 4], stride: 3, slots: 4, hintCost: 0.02},
        missesBeforeChain: {noise: 12}
    })) samples[name] = compare(opts);

    const grid = [];
    for (const latency of [0.05, 50]) {
        const deltas = [];
        for (const slots of [1, 4, 8, 50])
        for (const shape of [[1], [4], [8], [1, 1], [1, 4], [1, 1, 1, 1]])
        for (const rounds of [1, 2, 3, 4, 7, 10, 17, 21, 41, 89])
        for (const stride of [1, 3])
        for (const noise of [0, 4, 12]) {
            const options = {latency, slots, shape, rounds, stride, noise, hintCost: 0.02};
            const {stock, candidate} = compare(options);
            deltas.push({options, ms: candidate.ms - stock.ms});
        }
        deltas.sort((a, b) => a.ms - b.ms);
        grid.push({latency, count: deltas.length, best: deltas[0], worst: deltas.at(-1)});
    }
    // Reproduce the paired-package stock schedule by hand. The head
    // sees open ranges, the hidden child sees exact pins.
    if (samples.twoLevel.stock.ms !== 1070.5 || samples.twoLevel.stock.requests !== 159)
        throw Error("stock schedule");
    const ablation = {
        noReserve: simulate({noise: 12}),
        current: simulate({noise: 12, reserve: 2})
    };
    return {samples, grid, ablation};
}

console.log(JSON.stringify(screen(), null, 2));
