function check({seed = 1, roots = 2, depth = 4, fanout = 3, steps = 50, packages = 128, hot = 8, variants = 32, breakRestore = null} = {}) {
    let x = (seed >>> 0) || 1;
    function pick(n) {
        x ^= x << 13; x ^= x >>> 17; x ^= x << 5;
        return (x >>> 0) % n;
    }
    let probes = 0, forks = 0, copiedPairs = 0, removedPairs = 0, freshSets = 0;
    const hashes = {stock: 0, flat: 0, tiered: 0};
    const flat = new Set(), first = new Map(), more = new Set();
    const fk = [], pk = [], sk = [];
    const checkpoint = () => [fk.length, pk.length, sk.length];
    const initial = () => ({depth, lengths: [0, 0, 0], memo: new Map()});
    const pending = Array.from({length: roots}, initial);
    const copy = memo => new Map([...memo].map(([id, vs]) => [id, new Set(vs)]));
    function truncate(table, keys, length) {
        if (length > keys.length) throw Error("lost prefix");
        while (keys.length > length) table.delete(keys.pop());
    }
    const key = (id, v) => id * variants + v;
    while (pending.length) {
        const {depth, lengths: [f, p, s], memo} = pending.pop();
        removedPairs += fk.length - f;
        if (breakRestore !== "flat") truncate(flat, fk, f);
        if (breakRestore !== "more") truncate(more, sk, s);
        if (breakRestore !== "first") truncate(first, pk, p);
        // Equality of complete sets after every restore rules out stale hits,
        // even for IDs this sibling never probes.
        let size = 0;
        for (const [id, versions] of memo) {
            for (const v of versions) {
                size++;
                const k = key(id, v);
                if (!flat.has(k) || (first.get(id) !== v && !more.has(k))) throw Error("missing key");
                if (!first.has(id) || (first.get(id) === v && more.has(k))) throw Error("invalid tiers");
            }
        }
        if (size !== flat.size || size !== first.size + more.size) throw Error("stale key");
        forks++;
        for (let i = 0; i < steps; i++) {
            // IDs are intentionally reused across siblings. Most IDs always
            // have the same version. Hot IDs explore the full version range.
            const id = pick(packages), v = id < hot ? pick(variants) : 0, k = key(id, v);
            const known = memo.get(id), present = known?.has(v) ?? false;
            probes++;
            hashes.flat++;
            if (known) hashes.stock++;
            if (first.has(id) && first.get(id) !== v) hashes.tiered++;
            if (flat.has(k) !== present || (first.get(id) === v || more.has(k)) !== present)
                throw Error("membership divergence");
            // Model unavailable/Requires-Python candidates by dropping the vacancy.
            if (present || pick(5) === 0) continue;
            hashes.stock++;
            if (!known) { memo.set(id, new Set()); freshSets++; }
            memo.get(id).add(v);
            flat.add(k); fk.push(k);
            if (first.has(id)) { more.add(k); sk.push(k); }
            else { first.set(id, v); pk.push(id); }
        }
        if (depth) {
            const children = 1 + pick(fanout);
            const lengths = checkpoint();
            // Last materialization can take ownership of the Rc checkpoint.
            copiedPairs += (children - 1) * flat.size;
            pending.push({depth: depth - 1, lengths, memo});
            for (let i = 1; i < children; i++)
                pending.push({depth: depth - 1, lengths, memo: copy(memo)});
        }
    }
    return {probes, forks, copiedPairs, removedPairs, freshSets, hashes};
}

function validate(){
    const samples = {};
    for (const [name, opts] of Object.entries({
        singleton: {roots: 1, depth: 0, steps: 2000, packages: 4000, hot: 0},
        manyVersions: {roots: 1, depth: 0, steps: 2000, packages: 1, hot: 1, variants: 1000},
        forks: {depth: 5, packages: 2000, steps: 350}
    })) samples[name] = check(opts);
    let probes = 0, restores = 0;
    for (let seed = 1; seed <= 2048; seed++) {
        const r = check({seed, roots: 1 + seed % 3, depth: seed % 6,
            fanout: 1 + seed % 4, steps: seed % 37, packages: 1 + seed % 51, hot: seed % 31});
        probes += r.probes;
        restores += r.forks;
    }
    for (const mode of ["first", "more", "flat"]) {
        try { check({breakRestore: mode}); }
        catch (e) { if (e.message === "stale key") continue; throw e; }
        throw Error("did not detect omitted restore of " + mode);
    }
    return {seeds: 2048, probes, restores, mutationsDetected: 3, samples};
}

console.log(JSON.stringify(validate(), null, 2));
