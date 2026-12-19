const pins = [
    ["v0.6.0","8958d0e5b4e4b0b54ad1999b8eae93ac26e6da0c","06f14dbbeb5e45971f1a69c61113688e1661ac8f"],
    ["v0.6.5","b886226f3cc1813dee99b37b38bcd3a3861e6ae6","89d0920de5e5a329606e8ee5a6134fcc6dafab1b"],
    ["v0.6.15","417d4cdd71e4e06797e0e3435392a71aaf6510e1","fc899975680ab55f2f69b89f92bcec94a13b33cb"],
    ["v0.6.19","31b75de3dbb781d83ce28caae6f9d3d66bb50a81","04dfa7a1661addf9713fa8e737978ed0651f0179"],
    ["v1.0.0","d42e6bb9ab9dfe34cf52ec19fa95354b43a0b686","c07ae2e947e332978eee0400f220447a9aa7d346"],
    ["v1.0.1","9fd1d3e04e68fdb49a48b5fccec1743cd864b635","c07ae2e947e332978eee0400f220447a9aa7d346"],
    ["v1.0.2","98d00485b57cd7800b0eed29d41d2fa0e686ec17","5ac1608a934403e4935f0de9201eb14719bb4a40"],
    ["v1.0.3","98d00485b57cd7800b0eed29d41d2fa0e686ec17","5ac1608a934403e4935f0de9201eb14719bb4a40"],
    ["v1.0.4","8ffb4ccf56fdd444c6f5ff9bcf555ffd660c5ddb","6773edcab53f57df8524261058f259867859a5ad"],
    ["v1.0.5","1bd744a3653de94d22ca430dc2dff25652042c26","6773edcab53f57df8524261058f259867859a5ad"],
    ["v1.0.6","e666523896738ef66b8c718cf79a7a3690bd9267","c68d6bcd5565fe4d76be51b9395039a9874ad286"],
    ["v1.0.7","1c95ac7d02fe9402c8da499e73523eff75392193","441feb36222c05e8684c64013c5bf4f259ea3284"],
    ["v1.0.8","fd7abecf7040469f45d2b79cac63add9eff97b6d","752e83b8c21853450d9a900bfbf23e38a5fca455"],
    ["v1.0.9","9b6bc7cca38983320a1e8bf421c3c91d3c30b641","a72a8ec515ae3f8c9d9bc7add37c5d59b63573ad"],
    ["v1.0.10","20701d854441a69250bdef992702e5f397c45d61","a53d2bd8d6fb65fca33755e768ce540987ff8cfc"],
    ["v1.0.11","19d554a5d4dd4910a0702f01a2ad572e831ac914","e8dd1b61a5d4ab808b7d5e373be0d0f1ec550909"],
    ["v1.0.12","a7dbcd08f21310a999a926f9ac0a9924f35d6432","90db2fcdcf046429091837c9d350000cbfad40c0"],
    ["v1.0.13","ece56c4d2a5e4923695a2aeba8e41cb1a96a7834","0ab430b5fd1fe9446ac80bad601ce2cde2de8af0"],
    ["v1.0.14","6e2768669ee80595e8411b2bcca5d1d5fa4feb34","07c8a5986bbfcad7023521a6f022c6c5094aea0b"],
    ["v1.0.16","2e7ad01bb4589efa824c2b8fe627edd3a0f666f0","b44cfb09f879cbbb1076b53412d4a57abf9a1519"],
    ["v1.0.17","00ead0ee03898e8f6358b254dac71b8e48114939","0706ef76c5e09a27c513ddb54d3398cd9b22d2d3"],
    ["v1.0.18","175c6ae3531c411266c309818fa88d91a4824bad","144c50167097617935b85f612939075d4376b150"],
];

const transform = ({tag,project,lock}) => {
    // Preserve the workspace package as a fixed source per tag.
    project = project.replace(
        /^langflow-base\s*=.*path.*$/m, "langflow-base-"+tag.slice(1)+' = "*"');
    lock = lock.replace(/^name = "langflow-base"$/m,'name = "langflow-base-'+tag.slice(1)+'"');
    return {tag,project,lock};
};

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

    const {tags,all} = readLocks(releases.map(transform));
    const specs = specifiers();
    const matches = (spec,v) => specs.matches(specs.parse(spec),v);
    if (Object.values(all).some(r => !matches(r.python, "3.10.14")))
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

module.exports = {corpus, compile, specifiers};
