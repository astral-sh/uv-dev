function specifiers() {
    // Poetry operators and version syntax restricted to those in these inputs.
    const cache = new Map(), atoms = new Map();
    const ranks = {dev:-4, a:-3, b:-2, rc:-1, post:1};

    function ver(s) {
        if (cache.has(s)) return cache.get(s);
        const [,r,suffix,n] = s.match(/^(\d+(?:\.\d+)*)(?:\.?(dev|a|b|rc|post)\.?(\d*))?$/) ?? (()=>{throw Error('version '+s)})();
        const v = {r: r.split(".").map(Number), rank: ranks[suffix] ?? 0, serial: +(n || 0)};
        cache.set(s,v);
        return v;
    }

    function cmp(a,b) {
        a = ver(a);
        b = ver(b);
        for (let i = 0; i < Math.max(a.r.length,b.r.length); ++i) {
            const d = (a.r[i] || 0) - (b.r[i] || 0);
            if (d) return d;
        }
        return a.rank - b.rank || a.serial - b.serial;
    }

    // OR of lists of comparisons.
    function parse(s) {
        if (atoms.has(s)) return atoms.get(s);
        const groups = [];
        for (const union of s.split(/\s*\|\|\s*/)) {
            let clauses = [[]];
            for (const atom of union.split(",")) {
                let [,op = "==",v] = atom.trim().match(/^(~=?|\^|!=|==|<=?|>=?)?\s*(\S+)$/);
                if (v === "*") {
                    if (op !== "==") throw Error(atom);
                    continue;
                }
                const wild = v.endsWith(".*");
                if (wild) v = v.slice(0,-2);
                if (!wild && !["~","~=","^"].includes(op)) {
                    const cut = op === "<" && ver(v).rank === 0 ? v + ".dev0" : v;
                    for (const c of clauses) c.push([op,cut]);
                    continue;
                }
                const r = ver(v).r.slice(), n = r.length;
                let pos;
                if (wild) pos = n-1;
                else if (op === "~") pos = Math.min(1,n-1);
                else if (op === "~=") pos = Math.max(n-2,0);
                else pos = r.findIndex(x => x !== 0);
                if (pos < 0) pos = n-1;
                r.length = pos+1;
                ++r[pos];
                const lo = wild ? v + ".dev0" : v, hi = r.join(".") + ".dev0";
                if (op === "!=")
                    clauses = clauses.flatMap(c => [[...c,["<",lo]], [...c,[">=",hi]]]);
                else
                    for (const c of clauses) c.push([">=",lo], ["<",hi]);
            }
            groups.push(...clauses);
        }
        atoms.set(s,groups);
        return groups;
    }

    function matches(groups,v,offset = 0) {
        return groups.some(group => group.every(([op,b]) => {
            const d = cmp(v,b) || offset;
            switch (op) {
                case "==": return d === 0;
                case "!=": return d !== 0;
                case "<": return d < 0;
                case "<=": return d <= 0;
                case ">": return d > 0;
                case ">=": return d >= 0;
                default: throw Error(op);
            }
        }));
    }
    return {matches, parse, cmp, ver};
}

const compile = (records, manifests, specs) => {
    const {cmp, parse, matches} = specs;
    const names = ["$root"], ids = new Map(), pkgs = [{full: 15n}];
    function id(n) {
        if (!ids.has(n)) {
            ids.set(n, names.length);
            names.push(n);
            pkgs.push({cuts: new Set(), releases: [], masks: new Map()});
        }
        return ids.get(n);
    }
    function cutsFor(ds) {
        for (const [name, spec] of ds) {
            const pkg = pkgs[id(name)];
            if (name.endsWith("]")) cutsFor([[name.split("[")[0],spec]]);
            for (const group of parse(spec))
                for (const [,cut] of group) pkg.cuts.add(cut);
        }
    }
    for (const {name, v, deps} of Object.values(records)) {
        const p = pkgs[id(name)];
        p.cuts.add(v);
        p.releases.push({v, deps});
        cutsFor(deps);
    }
    for (const {root} of Object.values(manifests)) cutsFor(root);
    for (const p of pkgs.slice(1)) {
        p.releases.sort((a,b) => cmp(b.v, a.v));
        const cuts = [...p.cuts].sort(cmp).filter((v,i,a) => !i || cmp(v,a[i-1]));
        if (!cuts.length) cuts.push("0");
        p.points = [[cuts[0],-1], ...cuts.flatMap(v => [[v,0],[v,1]])]
            .map(([v,offset],i) => [v, offset, 2n << BigInt(i)]);
        // Bit 0 means the package is absent.
        p.full = (2n << BigInt(p.points.length)) - 1n;
        for (const r of p.releases)
            r.bit = p.points.find(([v,off]) => !off && !cmp(v,r.v))[2];
        for (const [i,r] of p.releases.entries()) {
            const hi = p.releases[i-1]?.bit ?? p.full+1n;
            const lo = p.releases[i+1]?.bit ?? 1n;
            if (hi <= r.bit || lo >= r.bit) throw Error("duplicate version");
            r.gap = hi - (lo << 1n);
        }
    }
    function convert([n, spec]) {
        const q = ids.get(n), p = pkgs[q];
        if (!p.masks.has(spec)) {
            const clause = parse(spec);
            const mask = p.points.reduce(
                (mask,[v,off,bit]) => matches(clause,v,off) ? mask | bit : mask, 0n);
            p.masks.set(spec, [q,mask,!!mask && !(mask & (mask-1n))]);
        }
        if(n.endsWith("]"))return p.masks.get(spec).concat(convert([n.split("[")[0],spec]));
        return p.masks.get(spec);
    }
    for (const p of pkgs.slice(1))
        for (const r of p.releases) r.deps = r.deps.map(convert);
    const cases = {};
    for (const [tag,{root,locked}] of Object.entries(manifests)) {
        const releases = [{v: "1", bit: 2n, gap: 2n, deps: root.map(convert)}];
        cases[tag] = {
            names, pkgs: [{full: 15n, releases}, ...pkgs.slice(1)],
            locked: names.map((n,i) => pkgs[i].releases?.find(r => locked[n]?.includes(r.v)))
        };
    }
    return cases;
};


module.exports={specifiers,compile};
