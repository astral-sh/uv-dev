const pins = [
    ["0.7.0","82e2aaeb2b382ce8fc2643ba2e7cf8c64819256a","358f9f8510c724d49b12c3fd37b44fd6bb3d07b8"],
    ["0.8.0","dc7e271ccf4053cbeeddccfde34bdd5ca75e329a","103423e5c76b8b62d9c45a85d84ddeda1f1bcc5b"],
    ["0.9.0","fe9e64907b4c3d9a8654b79c0cdd2b631d425993","4fb8d54f118528a6f95787bdf6aafb24d648cc31"],
    ["0.10.0","c2c62ffecd5df368d61d03d7e375d8848f21d36d","9239b1f8873d0af556e68b6882801b08d4491668"],
    ["0.11.0","a79e1641d0b10241aee96ea031af5e078dc5de9e","2a93fa38f9846926b31d425d4677c17b5fe0197b"],
    ["0.12.0","79857f81635eb0db53cc6e62d4c4ada3001dd38e","958673a00bf947881e682cdf1030090e1b96fa20"],
    ["0.13.0","1bdcf5a1a892fa00140a11dfe7b43d5194199f7c","dcd8982c37030b35f001659847773cf513451e16"],
    ["0.14.0","a20c129e9c2604db33eaaa759313e008d509b273","2cdd07202cd036d1b8b32c547ffab248b19d1bad"],
    ["0.15.0","1738899e81627ae7b29fe622f784e91663a66cb6","fa5b1ebbdede7babfc464ab718612370128faeff"],
    ["1.0.0","1de0b0d745b6a74f4df39f044979365e9fb032a4","1bfb714983cabf9e495810dde874cf64b2c3d15f"],
    ["1.1.0","0e91e533b1d2ee27d8d694631e8f6e8ddaddb5fe","68516ca1f3cb519e326d37abec95feef9988bb16"],
    ["1.2.0","38793522937041f88707be84879ee5e1ab2306e3","a91023707ef7416898350183783b5180a2337568"],
];

function readLocks(releases) {
    const tags = {}, all = {}, omitted = new Set();
    const normalize = s => s.replace(/^"|"$/g, "").replace(/[._-]+/g, "-").toLowerCase();
    const section = (s, key) => s.split("[" + key + "]\n")[1]?.split(/\n\[/)[0];

    function dependencies(s = "") {
        const out = [];
        const lines = s.replace(/= \[\s*\n[\s\S]*?\n\]/g, "= [omitted]").split("\n");
        for (const raw of lines) {
            const line = raw.split("#")[0].trim();
            if (!line) continue;
            const [,key,value] = line.match(/^("[^"]+"|[\w.-]+)\s*=\s*(.+)$/);
            const name = normalize(key);
            if (name === "python") continue;
            if (value.startsWith("[") ||
                /\b(markers|python|platform|source|url|path|optional)\s*=/.test(value)) {
                omitted.add(line);
                continue;
            }
            const spec = value.startsWith('"')
                ? JSON.parse(value) : value.match(/\bversion\s*=\s*"([^"]*)"/)[1];
            out.push([name, spec]);
        }
        return out;
    }

    for (const {tag, project, lock} of releases) {
        const direct = section(project, "tool.poetry.dependencies");
        if (!direct) throw Error(tag);
        const root = dependencies(direct), locked = {};
        tags[tag] = {root, locked};
        for (const record of lock.split(/^\[\[package\]\]$/m).slice(1)) {
            const read = key => record.match(new RegExp('^' + key + ' = "([^"]+)"', 'm'))[1];
            const name = normalize(read("name"));
            const v = read("version"), python = read("python-versions");
            (locked[name] ??= []).push(v);
            const deps = dependencies(section(record, "package.dependencies"));
            deps.sort(([a],[b]) => a < b ? -1 : a > b ? 1 : 0);
            const release = {name,v,python,deps}, id = name + "@" + v;
            if (all[id] && JSON.stringify(all[id]) !== JSON.stringify(release))
                throw Error("inconsistent metadata for " + id);
            all[id] = release;
        }
    }
    return {tags, all, omitted};
}

function specifiers() {
    // Poetry operators and version syntax restricted to those in these inputs.
    const cache = new Map(), atoms = new Map();
    const ranks = {dev:-4, a:-3, b:-2, rc:-1, post:1};

    function ver(s) {
        if (cache.has(s)) return cache.get(s);
        const [,r,suffix,n] = s.match(/^(\d+(?:\.\d+)*)(?:\.?(dev|a|b|rc|post)\.?(\d*))?$/);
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

async function corpus(readBlob) {
    const releases = [];
    for (const [tag,project,lock] of pins)
        releases.push({tag, project: await readBlob(project), lock: await readBlob(lock)});

    const {tags,all} = readLocks(releases);
    const specs = specifiers();
    const matches = (spec,v) => specs.matches(specs.parse(spec),v);
    if (Object.values(all).some(r => !matches(r.python, "3.11.8")))
        throw Error("incompatible interpreter");

    const validation = {};
    for (const [tag,{root,locked}] of Object.entries(tags)) {
        const prior = {};
        function walk(deps) {
            for (const [n,spec] of deps) {
                const vs = locked[n].filter(v => matches(spec,v));
                if (vs.length !== 1 || (prior[n] && prior[n] !== vs[0]))
                    throw Error("inconsistent lock at " + tag + " " + n);
                if (!prior[n]) {
                    prior[n] = vs[0];
                    walk(all[n + "@" + vs[0]].deps);
                }
            }
        }
        walk(root);
        validation[tag] = {...prior, $root: "1"};
    }

    return {cases: compile(all,tags,specs), validation, all, tags, specs};
}

module.exports = {corpus};
