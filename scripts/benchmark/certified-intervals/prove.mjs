// Offline mechanism test. Capture is a separate, untimed operation.
import {createHash} from "node:crypto";
import {mkdir, readFile, writeFile} from "node:fs/promises";
import {join} from "node:path";

function wheelCatalog(listing) {
    const cutoff = Date.parse("2026-10-21T00:00:00Z");
    const out = new Map();
    for (const w of listing.files) {
        if (!w.filename.startsWith("boto3-1.43.") || !w.filename.endsWith(".whl")) continue;
        const m = /^boto3-(1\.43\.(0|[1-9]\d{0,2}))-py3-none-any\.whl$/.exec(w.filename);
        const digest = w["core-metadata"]?.sha256;
        if (!m || w.yanked || w["requires-python"] !== ">=3.10" ||
            !(Date.parse(w["upload-time"]) < cutoff) || !/^[a-f0-9]{64}$/.test(digest) ||
            out.has(+m[2])) throw Error("unsupported catalog");
        out.set(+m[2], {version: m[1], filename: w.filename, url: w.url, digest});
    }
    if (out.size !== 117 || Array.from({length: 117}, (_, i) => i).some(i => !out.has(i))) {
        throw Error("unexpected fixture");
    }
    return Array.from({length: 117}, (_, i) => out.get(116 - i));
}

// Diagnostic parser for the frozen boto3 wheels, not a general metadata parser.
function template(raw, version) {
    if (!/^1\.43\.(0|[1-9]\d{0,2})$/.test(version)) return;
    const end = raw.indexOf("\n\n");
    if (end < 0 || /[\x00\r]/.test(raw)) return;
    const fields = new Map();
    let start = 0;
    for (const line of raw.slice(0, end).split("\n")) {
        const match = /^([A-Za-z][A-Za-z-]*): (\S.*)$/.exec(line);
        if (!match) return;
        const [, key, value] = match;
        const name = key.toLowerCase();
        if (!fields.has(name)) fields.set(name, []);
        fields.get(name).push({value, offset: start + key.length + 2});
        start += line.length + 1;
    }
    const only = name => fields.get(name)?.length === 1 ? fields.get(name)[0] : null;
    if (only("name")?.value !== "boto3" || only("version")?.value !== version ||
        only("metadata-version")?.value !== "2.1" ||
        !/^>=\s?3\.10$/.test(only("requires-python")?.value ?? "") ||
        fields.has("dynamic")) return;
    const deps = (fields.get("requires-dist") ?? [])
        .filter(({value}) => /^botocore\s+\(/i.test(value));
    const prefix = "botocore (<1.44.0,>=";
    if (deps.length !== 1 || deps[0].value !== prefix + version + ")") return;

    // Replacing only these two numeric spans cannot introduce a new header,
    // change a marker, or edit a Requires-Dist line in the description.
    const [a, b] = [only("version").offset, deps[0].offset + prefix.length].sort((x, y) => x - y);
    const head = raw.slice(0, a), middle = raw.slice(a + version.length, b), tail = raw.slice(b + version.length);
    return v => /^1\.43\.(0|[1-9]\d{0,2})$/.test(v) ? head + v + middle + v + tail : undefined;
}

function run({catalog, origin, pin, hash, fast}) {
    let predict, firstUnblocked = null, fallback = null;
    let reads = 0, parsed = 0, trials = 0, hits = 0, trialBytes = 0;
    const blocks = [];
    const patch = v => Number(v.split(".")[2]);
    if (!/^1\.43\.(0|[1-9]\d{0,2})$/.test(pin)) throw Error("out of scope pin");
    for (const {version, digest} of catalog) {
        let raw, hit = false;
        if (fast && predict) {
            raw = predict(version);
            if (raw) {
                // Frozen metadata is ASCII. Here .length is a byte count.
                trialBytes += raw.length;
                trials++;
                hit = hash(raw) === digest;
                if (hit) hits++;
            }
        }
        if (!hit) {
            raw = origin(version);
            reads++;
            if (hash(raw) !== digest) throw Error("uncertified origin");
        }
        if (!hit || patch(version) <= patch(pin)) {
            // Count the first unblocked release as a header inspection too.
            predict = template(raw, version);
            parsed++;
            if (!predict) { fallback = version; break; }
        }
        if (patch(version) <= patch(pin)) {
            firstUnblocked = version;
            break;
        }
        // All versions in this block require botocore > pin. A miss starts
        // a new block. Missing catalog entries are never implicitly included.
        if (!blocks.length || !hit) blocks.push([]);
        blocks.at(-1).push(version);
    }
    return {fallback, reads, parsed, trials, hits, trialBytes, firstUnblocked, blocks};
}

function screen(catalog, origin, hash) {
    // Read every true lower bound independently of the predictor.
    const bound = new Map(), shapes = new Map();
    for (const {version, digest} of catalog) {
        const bytes = origin(version);
        if (hash(bytes) !== digest || /[^\x00-\x7f]/.test(bytes)) throw Error(version);
        const lines = bytes.split("\n\n")[0].split("\n").filter(x => x.startsWith("Requires-Dist: "));
        const dep = lines.find(x => x.startsWith("Requires-Dist: botocore ("));
        const parsed = /^Requires-Dist: botocore \(<1\.44\.0,>=1\.43\.(\d+)\)$/.exec(dep);
        if (!parsed) throw Error("unexpected truth data");
        bound.set(version, +parsed[1]);
        shapes.set(version, lines.sort().join("\n"));
    }

    const summary = {};
    let checkedAssignments = 0, blocked = 0;
    for (let i = 0; i <= 116; i++) {
        const pin = "1.43." + i, args = {catalog, origin, pin, hash};
        const slow = run({...args, fast: false}), fast = run({...args, fast: true});
        const split = catalog.findIndex(c => bound.get(c.version) <= i);
        const expected = catalog.slice(0, split).map(c => c.version);
        for (const result of [slow, fast]) {
            if (result.fallback || result.firstUnblocked !== catalog[split].version ||
                result.blocks.flat().join() !== expected.join()) throw Error("invalid exclusion for " + pin);
        }
        // Let the branch decision change after learning a block. For every q,
        // adding the weaker summary must preserve the complete solution set.
        for (const versions of fast.blocks) {
            const commonLower = Math.min(...versions.map(v => +v.split(".")[2]));
            for (const parent of versions) {
                for (let q = -1; q <= 117; q++) { // Include absence and one later release.
                    checkedAssignments++;
                    if (q >= bound.get(parent) && q < commonLower) throw Error("over-pruned");
                }
                blocked++;
            }
        }
        if ([29, 36, 56, 62, 75, 116].includes(i)) {
            summary[pin] = {
                firstUnblocked: fast.firstUnblocked,
                distinctRejectedDependencies: new Set(expected.map(v => shapes.get(v))).size,
                reads: [slow.reads, fast.reads], headers: [slow.parsed, fast.parsed],
                extraHashBytes: fast.trialBytes,
                blocks: fast.blocks.map(b => [b.at(-1), b[0]])
            };
        }
    }
    return {pins: 117, checkedAssignments, blocked, summary};
}

function adversarial(catalog, origin, hash) {
    const target = "1.43.114";
    const args = {catalog, origin, pin: "1.43.36", hash, fast: true};
    const tested = [];
    const reaches = r => r.blocks.flat().includes(target);

    function modified(label, update) {
        const newBody = update(origin(target));
        if (newBody === origin(target)) throw Error("ineffective mutation");
        const r = run({...args,
            catalog: catalog.map(c => c.version !== target ? c : {...c, digest: hash(newBody)}),
            origin: v => v === target ? newBody : origin(v)
        });
        if (r.fallback !== target || reaches(r)) throw Error(label);
        tested.push(label);
    }
    const dep = "Requires-Dist: botocore (<1.44.0,>=1.43.114)";
    modified("weaker bound", raw => raw.replace(dep, dep.replace(".114)", ".20)")));
    modified("conditional dependency", raw => raw.replace(dep, dep + "; sys_platform == 'linux'"));
    modified("duplicate dependency", raw => raw.replace(dep, dep + "\n" + dep));
    modified("folded dependency", raw => raw.replace(dep, dep.replace(" (", "\n (")));
    modified("dependency only in description", raw => raw.replace(dep + "\n", "") + "\n" + dep);
    modified("duplicate version with different case", raw => "VERSION: 1.43.19\n" + raw);
    modified("dynamic metadata", raw => "Dynamic: Requires-Dist\n" + raw);
    modified("different package", raw => raw.replace("Name: boto3", "Name: other"));
    modified("different Python requirement", raw => raw.replace(/^Requires-Python:.*$/m, "Requires-Python: >=4"));

    const hole = run({...args, catalog: catalog.filter(c => c.version !== target)});
    if (reaches(hole) || hole.firstUnblocked !== "1.43.36") throw Error("invented coverage");
    tested.push("hole excluded");

    const corrupt = catalog.map(c => c.version === target ? {...c, digest: "0".repeat(64)} : c);
    try { run({...args, catalog: corrupt}); }
    catch (e) { if (e.message === "uncertified origin") tested.push("corrupt digest"); else throw e; }
    if (tested.at(-1) !== "corrupt digest") throw Error("corruption accepted");
    return tested;
}

// Adapted from the fleet's finite-domain solver for the varying-pin projection
// experiment. Changes include BigInt domains, preferences, conflict observation
// and injection of dependencies for certified, unvisited versions.
function solve({repo, width}, mode = "stock", options = {}) {
    const ALL = (1n << BigInt(width + 1)) - 1n, FULL = ALL ^ 1n;
    const high = m => m ? m.toString(2).length - 1 : -1;
    const adj = repo.map(() => []), hist = repo.map(() => []);
    const visited = repo.map(() => 0n), rank = new Map([[0, 0]]), pins = new Set();
    const avail = repo.map(vs => vs.reduce((m, d, v) => m | (d ? 1n << BigInt(v) : 0n), 0n));
    const buckets = new Map();
    const events = options.trace ? [] : null;
    const stats = {searches: 0, attempts: 0, pairs: 0, conflicts: 0, jumps: 0, clauses: 0,
        inspections: 0, resolutions: 0, projectionScans: 0, projected: 0, proofNodes: 0};
    let level = 0, index = 0, fuel = options.fuel ?? 100000;
    const tick = () => {if (!--fuel) throw Error("fuel");};
    const sub = (a,b) => !(a & ~b);
    const domain = p => hist[p].at(-1)?.d ?? ALL;
    const undecided = p => !(domain(p) & 1n) && hist[p].at(-1)?.why;
    const make = (ts, edge) => ({ts: new Map(ts.filter(([,t]) => t !== ALL)), edge});
    const install = c => {
        stats.clauses++;
        for (const [p] of c.ts) adj[p].push(c);
    };
    const dependency = (p,m,q,r) =>
        p === q ? make([[p,m & ~r]]) : make([[p,m],[q,ALL ^ r]], [p,m,q,r]);
    const addDep = (p,m,q,r) => {
        const raw = dependency(p,m,q,r);
        let active = raw;
        if (p !== q) {
            const key = p + "/" + q + "/" + r;
            const old = buckets.get(key);
            if (old) {
                active = dependency(p,m | old.ts.get(p),q,r);
                for (const [v] of old.ts) adj[v].splice(adj[v].indexOf(old),1);
            }
            buckets.set(key,active);
        }
        install(active);
        if (!rank.has(q)) rank.set(q,rank.size);
        if (r && !(r & (r-1n))) pins.add(q);
        return raw;
    };
    const prior = (a,b,p) => {
        stats.resolutions++;
        const ts = new Map(a.ts);
        for (const [q,t] of b.ts)
            ts.set(q, q === p ? ts.get(q) | t : (ts.get(q) ?? ALL) & t);
        return make([...ts]);
    };
    const relation = (c, hypothetical = -1, version = 0n) => {
        let almost = -1;
        for (const [p,t] of c.ts) {
            let d = hypothetical === p ? version : domain(p);
            if (sub(d,t)) continue;
            if (!(d & t) || almost >= 0) return -2;
            almost = p;
        }
        return almost;
    };
    const derive = (p,c) => {
        const d = domain(p) & ~c.ts.get(p);
        if (!d || d === domain(p)) throw Error("not asserting");
        events?.push(["derive",level,p,d]);
        hist[p].push({d, level, index:index++, why:c});
    };
    const backjump = original => {
        let c = original;
        while (c.ts.size && !(c.ts.size === 1 && ((c.ts.get(0) ?? 0n) & 2n))) {
            tick();
            let latest = null, p, runner = 1;
            for (const [q,t] of c.ts) {
                const w = hist[q].find(h => sub(h.d,t));
                if (!w) throw Error("missing satisfier");
                if (!latest || w.index > latest.index) {
                    if (latest) runner = Math.max(runner,latest.level);
                    latest = w; p = q;
                } else runner = Math.max(runner,w.level);
            }
            const own = latest.why ? ALL ^ latest.why.ts.get(p) : latest.d;
            const residual = own & ~c.ts.get(p);
            runner = Math.max(runner,hist[p].find(h => !(h.d & residual)).level);
            if (runner < latest.level) {
                events?.push(["jump",level,runner,p,[...c.ts]]);
                stats.jumps++;
                level = runner;
                for (const hs of hist) while (hs.at(-1)?.level > level) hs.pop();
                if (original !== c) install(c);
                derive(p,c);
                return p;
            }
            if (!latest.why) throw Error("missing reason");
            c = prior(c,latest.why,p);
        }
        return -1;
    };

    const project = changed => {
        const groups = new Map();
        for (const c of adj[changed]) {
            stats.projectionScans++;
            if (!c.edge) continue;
            const [p,m,q,r] = c.edge;
            if (!r || !undecided(p) || !(domain(p) & m) || sub(domain(p),m)) continue;
            const key = p * repo.length + q;
            if (!groups.has(key)) groups.set(key,[]);
            groups.get(key).push(c);
        }
        for (const key of [...groups.keys()].sort((a,b)=>a-b)) {
            const cs = groups.get(key), [p,,q] = cs[0].edge;
            if (cs.length < 2) continue;
            const cover = cs.reduce((a,c) => a | c.edge[1],0n);
            if (!sub(domain(p),cover)) continue;
            const allow = cs.reduce((a,c) => a | c.edge[3],0n);
            if (sub(domain(q),allow)) continue;
            events?.push(["project",level,p,cover,q,allow]);
            stats.projected++;
            function tree(start,end) {
                if (end - start === 1) return cs[start];
                const mid = (start+end) >> 1;
                stats.proofNodes++;
                return prior(tree(start,mid),tree(mid,end),p);
            }
            install(tree(0,cs.length));
            return p;
        }
        return -1;
    };
    const propagate = first => {
        const todo = [first];
        let last = -1;
        for (;;) {
            tick();
            let p = todo.pop();
            if (p === undefined) {
                p = mode === "project" && last >= 0 ? project(last) : -1;
                last = -1;
                if (p < 0) return true;
            }
            for (let i = adj[p].length-1; i >= 0; i--) {
                stats.inspections++;
                const c = adj[p][i], q = relation(c);
                if (q >= 0) {
                    derive(q,c);
                    if (!todo.includes(q)) todo.push(q);
                } else if (q === -1) {
                    options.observe?.(c, domain);
                    stats.conflicts++;
                    last = backjump(c);
                    if (last < 0) return false;
                    todo.length = 0; todo.push(last);
                    break;
                }
            }
        }
    };
    let next = 0;
    install(make([[0, ALL ^ 2n]]));
    const result = solution => ({stats,events,solution,visited});
    while (propagate(next)) {
        tick();
        next = -1;
        let best = Infinity;
        for (const [p,r] of rank) {
            const cost = p === 0 ? -1 : r + (pins.has(p) ? 0 : repo.length);
            if (cost < best && undecided(p)) {next = p; best = cost;}
        }
        if (next < 0) return result(hist.map(h => h.length && !h.at(-1).why ?
            high(h.at(-1).d) : 0));
        const mask = avail[next] & domain(next);
        stats.searches++;
        if (!mask) {
            events?.push(["missing",next,domain(next)]);
            install(make([[next,domain(next)]]));
            continue;
        }
        const prefer = options.preferences?.[next];
        const v = prefer && (mask & (1n << BigInt(prefer))) ? prefer : high(mask);
        const bit = 1n << BigInt(v);
        stats.attempts++;
        events?.push(["try",level,next,v]);
        if (!(visited[next] & bit)) {
            visited[next] |= bit; stats.pairs++;
            let m = bit;
            for (let b = bit >> 1n; b > 1n && !(avail[next] & b); b >>= 1n) m |= b;
            for (let b = bit << 1n; b <= FULL && !(avail[next] & b); b <<= 1n) m |= b;
            const fresh = repo[next][v].map(([q,r]) => addDep(next,m,q,r));
            if (options.certify) {
                for (const [parents, q, required] of options.certify(next, v, domain)) {
                    fresh.push(addDep(next, parents, q, required));
                }
            }
            if (stats.jumps) {
                const conflict = fresh.find(c => relation(c, next, bit) === -1);
                if (conflict) {
                    options.observe?.(conflict, domain);
                    continue;
                }
            }
        }
        hist[next].push({d:bit,level:++level,index:index++,why:null});
    }
    return result(null);
}

function blockTrial(catalog, origin, hash, {
    cap = 56, earlyParent = false, escape = false, unsat = false, preferOld = false, escapeExcludesHead = false
} = {}, strategy = "stock") {
    const parent = 3, child = 4;
    const bit = n => 1n << BigInt(n + 1);
    const through = n => bit(n + 1) - 2n;
    const full = through(116);
    const atLeast = n => full & ~through(n - 1);
    // An optional parent-first order models a resolver meeting the open release
    // request before learning the transitive restriction. 'escape' gives the
    // cap package a different release that would lift the cap after a backjump.
    const root = [[1, full], [2, full]];
    const allowedParent = unsat ? atLeast(cap + 1) : full;
    if (earlyParent) root.unshift([parent, allowedParent]);
    const alternative = [[child, full]];
    if (escapeExcludesHead) alternative.push([parent, through(115)]);
    const capper = [null, ...(escape ? [alternative] : []), [[child, through(cap)]]];
    const parents = [null], children = [null];
    const ascending = [...catalog].reverse();
    for (const {version} of ascending) {
        const headers = origin(version).split("\n\n")[0];
        const lower = +headers.match(/^Requires-Dist: botocore \(<1\.44\.0,>=1\.43\.(\d+)\)$/m)[1];
        parents.push([[child, atLeast(lower)]]);
        children.push([]);
    }
    const repo = [[null, root], capper, [null, [[parent, allowedParent]]], parents, children];

    let extraClauses = 0, hashTrials = 0;
    const options = {};
    if (preferOld) options.preferences = {[parent]: cap + 1};
    if (["block", "per-version", "hint", "delayed"].includes(strategy)) {
        let remembered, confirmed = false;
        if (strategy === "hint" || strategy === "delayed") {
            // An abandoned branch supplies a scan target. No inference is
            // made from the hint. Each emitted edge has its own certificate.
            options.observe = (conflict, domain) => {
                if (conflict.edge?.[2] === child) {
                    const next = conflict.edge[0] === parent ? domain(child) : conflict.edge[3];
                    if (remembered !== next) confirmed = false;
                    remembered = next;
                }
            };
        }
        options.certify = (p, v, domain) => {
            const patch = v - 1;
            if (p !== parent) return [];
            let blocker = domain(child);
            if (blocker & atLeast(patch)) {
                blocker = remembered;
                if (blocker == null || blocker & atLeast(patch)) return [];
                if (strategy === "delayed" && !confirmed) {
                    confirmed = true;
                    return [];
                }
            }
            const seed = ascending[patch].version;
            const render = template(origin(seed), seed);
            if (!render) return [];
            const exact = [];
            let mask = bit(patch), low = patch;
            // The current release already has its original edge.
            for (let i = patch - 1; i >= 0; i--) {
                if (blocker & atLeast(i)) break;
                const target = ascending[i];
                hashTrials++;
                if (hash(render(target.version)) !== target.digest) break;
                exact.push([bit(i), child, atLeast(i)]);
                mask |= bit(i);
                low = i;
            }
            if (!exact.length) return [];
            const extra = strategy === "per-version" ? exact : [[mask, child, atLeast(low)]];
            extraClauses += extra.length;
            return extra;
        };
    }
    const {stats, solution} = solve({width: 117, repo}, strategy, options);
    if (solution) {
        for (const [p, v] of solution.entries()) {
            for (const [q, allowed] of repo[p][v] ?? []) {
                if (!(allowed & bit(solution[q] - 1))) throw Error("invalid solution");
            }
        }
    }
    return {stats, extraClauses, hashTrials, solution};
}

function trialScreen(catalog, origin, hash) {
    const inputs = {
        transitive: {},
        earlyParent: {earlyParent: true},
        keepPreferredParent: {preferOld: true},
        compatibleHead: {cap: 116},
        unsat: {unsat: true},
        mustReleaseCap: {unsat: true, escape: true},
        staleHint: {earlyParent: true, escape: true, escapeExcludesHead: true},
        releaseCapBeforeParent: {earlyParent: true, unsat: true, escape: true}
    };
    const report = {};
    for (const [name, input] of Object.entries(inputs)) {
        const row = report[name] = {};
        for (const strategy of ["stock", "project", "per-version", "block", "hint", "delayed"]) {
            const r = row[strategy] = blockTrial(catalog, origin, hash, input, strategy);
            if ((!r.solution) !== (name === "unsat")) throw Error("satisfiability " + name);
            if (JSON.stringify(r.solution) !== JSON.stringify(row.stock.solution)) {
                throw Error("selection " + name);
            }
        }
    }
    return report;
}

const hash = value => createHash("sha256").update(value).digest("hex");
const [mode, directory] = process.argv.slice(2);
const listingUrl = "https://raw.githubusercontent.com/openrewrite/rewrite-python-lock-fixtures/" +
    "542ae31a52b8423e6429ff358da59f1eb5d5842c/lock/repository/uv/" +
    "astral-sh__python-build-standalone__upgrade/http/boto3-listing-json";
const expected = "a289ae62331762961f4ac1ac7eff561ffe041799ff8dceececaf0a154c91201b";
if (!directory || !["capture", "check"].includes(mode)) throw Error("Use: node prove.mjs capture|check DIRECTORY");
async function artifact(url, filename, digest) {
    const path = join(directory, filename);
    try {
        const bytes = await readFile(path);
        if (hash(bytes) !== digest) throw Error("digest mismatch for " + filename);
        return bytes;
    } catch (e) {
        if (mode !== "capture" || e.code !== "ENOENT") throw e;
    }
    const response = await fetch(url);
    if (!response.ok) throw Error(url + ": HTTP " + response.status);
    const bytes = Buffer.from(await response.arrayBuffer());
    if (hash(bytes) !== digest) throw Error("digest mismatch for " + filename);
    await writeFile(path, bytes, {flag: "wx"});
    return bytes;
}
if (mode === "capture") await mkdir(directory, {recursive: true});
const listing = await artifact(listingUrl, "listing.json", expected);
const catalog = wheelCatalog(JSON.parse(listing));
const bodies = new Map();
for (const w of catalog) {
    const url = new URL(w.url + ".metadata");
    if (url.origin !== "https://files.pythonhosted.org") throw Error("unexpected origin");
    bodies.set(w.version, (await artifact(url, w.filename + ".metadata", w.digest)).toString("utf8"));
}
const origin = v => bodies.get(v);
if (mode === "check") {
    console.log(JSON.stringify({
        adversarial: adversarial(catalog, origin, hash),
        ...screen(catalog, origin, hash),
        propagation: trialScreen(catalog, origin, hash)
    }, null, 2));
}
