// SPDX-License-Identifier: MPL-2.0
// Adapted fleet corpus. See README.md for provenance.
import {readFileSync} from "node:fs"
import {execFileSync} from "node:child_process"
import {createHash} from "node:crypto"
import {pack} from "./pack.mjs"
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

// Append this to the Langflow corpus recipe in message 113df689.
const releaseRepository="pombredanne/pypi-data";
const releaseCommit="ea35b99da8e3a840b577584573378e599936dd05";
const releasePins=[
  [
    "chromadb",
    "ff033418962a17f60c326e7d62c8b810304c646b"
  ],
  [
    "supabase",
    "28e2b2cc7ba4153d1a7dadb49ee9db80ed90ea91"
  ],
  [
    "langchain-experimental",
    "f522ef73107d313b9256d4010194e27de2c58cab"
  ],
  [
    "langfuse",
    "eec6c9a3a504fa8f19d3e6cf12189e06061354d1"
  ],
  [
    "wrapt",
    "3e2d59a2cb5b0976561744f324f741e331d56c45"
  ],
  [
    "langchain-community",
    "1383dcd15820e0328b4e3d2acfc8cc955709042c"
  ],
  [
    "langchain-core",
    "7bd8ddd5c062faae09f8a4d43dfbcb0e162def14"
  ],
  [
    "httpx",
    "17783a856a92b1ded2e46feb107693bed736af8e"
  ],
  [
    "opentelemetry-api",
    "5196a3558b2e33e664455c8e6943f7758eed20a2"
  ],
  [
    "opentelemetry-exporter-otlp-proto-grpc",
    "df3ef58b445f8bb5b5ee1d2d70afbd960d9df2ed"
  ],
  [
    "opentelemetry-exporter-otlp-proto-common",
    "e4d09bf598bbb3d081446d07182a936e52b33edb"
  ],
  [
    "opentelemetry-proto",
    "2ca9ada47e1418acbee72a15d627e4a5df555855"
  ],
  [
    "opentelemetry-instrumentation-fastapi",
    "469da2edb7bd14abbb254517a82e39e12c51dc4e"
  ],
  [
    "opentelemetry-instrumentation",
    "00332a03a0b2bc5196d90c268c9f43922a88e78a"
  ],
  [
    "opentelemetry-instrumentation-asgi",
    "98e0971bf45c78d991b368793919ae8e5852832a"
  ],
  [
    "opentelemetry-semantic-conventions",
    "77cc8cb7e900255680649a6b323bcf7286302a75"
  ],
  [
    "opentelemetry-util-http",
    "ef9577fa2e8861a84f7f1dfd575ca387fd37542b"
  ],
  [
    "opentelemetry-sdk",
    "d7dc21b73cb584601d9f06fd3017521d3ba8e6a4"
  ],
  [
    "unstructured-client",
    "b9beb6eb1646576560c87d9f5fde29d9a83e8624"
  ],
  [
    "grpcio-tools",
    "3d540d59f5ce9e17efe2fb5630f1058c71c97ca7"
  ],
  [
    "opentelemetry-exporter-otlp",
    "f5ba26fa5a23a96bead50fd1afa04dde399c286e"
  ],
  [
    "opentelemetry-exporter-otlp-proto-http",
    "063d3ce071d617802f50abf3093e78583db2b1bd"
  ],
  [
    "realtime",
    "3ec25adfbd11f75cefdce269ae74e4b31943ea62"
  ]
];
const supplement=({all,tags,specs},histories,compile)=>{
 const {ver,parse,matches,cmp}=specs;
 const python="3.10.14", start="2023-09-01",end="2024-10-01";
 const reject={},added={},common=[];
 for(const [name,history] of Object.entries(histories)){
  const originals=Object.values(all).filter(r=>r.name===name);
  const preOnly=originals.every(r=>ver(r.v).rank<0);
  for(const [v,{info,urls}] of Object.entries(history)){
   const skip=why=>reject[why]=(reject[why]??0)+1;
   if(!urls.some(u=>u.upload_time>=start&&u.upload_time<end&&!u.yanked&&u.packagetype==="bdist_wheel")){skip("outside window or no wheel");continue}
   if(!Array.isArray(info.requires_dist)){skip("ambiguous requires_dist");continue}
   try{
    if(ver(v).rank<0&&!preOnly){skip("prerelease");continue}
    const supported=info.requires_python||"*";
    if(!matches(parse(supported),python)){skip("Python");continue}
    if(!urls.some(u=>u.upload_time>=start&&u.upload_time<end&&!u.yanked&&u.packagetype==="bdist_wheel"&&matches(parse(u.requires_python||"*"),python))){skip("wheel Python");continue}
    const deps=new Map();
    for(const line of info.requires_dist){
     if(line.includes(";"))continue;
     const [,raw,s]=line.trim().match(/^([\w.-]+)(?:\s*\[[^\]]+\])?\s*(.*)$/);
     const p=raw.toLowerCase().replace(/[._-]+/g,"-");
     const spec=s.replace(/^\((.*)\)$/,"$1").trim()||"*";
     if(deps.has(p)&&deps.get(p)!=="*"&&spec!=="*")deps.set(p,deps.get(p)+","+spec);
     else if(!deps.has(p)||spec!=="*")deps.set(p,spec);
    }
    for(let spec of deps.values())parse(spec);
    const release={name,v,python:supported,deps:[...deps].sort(([a],[b])=>a<b?-1:a>b?1:0)};
    const previous=originals.find(r=>cmp(r.v,v)===0);
    if(previous){common.push([previous,release]);continue}
    added[name+"@"+v]=release;
   }catch{skip("unsupported specifier or version")}
  }
 }
 function index(releases){
  const map=new Map();
  for(const {name,v} of Object.values(releases)){
   if(!map.has(name))map.set(name,[]);
   map.get(name).push(v);
  }
  return map;
 }
 const unsupported=[];
 for(;;){
  const versions=index({...all,...added});
  const remove=Object.entries(added).filter(([,r])=>r.deps.some(
   ([n,s])=>!versions.get(n)?.some(v=>matches(parse(s),v))));
  if(!remove.length)break;
  unsupported.push(remove.length);
  for(const [key] of remove)delete added[key];
 }
 const together={...all,...added},vs=index(together);
 function acceptsSame(a,b){
  const deps=new Map(b.deps);
  return a.deps.length===b.deps.length&&a.deps.every(([n,s])=>deps.has(n)&&
   (vs.get(n)??[]).every(v=>matches(parse(s),v)===matches(parse(deps.get(n)),v)));
 }
 const mismatches=common.filter(([a,b])=>!acceptsSame(a,b));
 return {cases:compile(together,tags,specs),added,reject,unsupported,common:common.length,mismatches};
};
async function enriched(readBlob) {
 const original=await corpus(readBlob);
 const histories=Object.fromEntries(await Promise.all(releasePins.map(async([name,sha])=>[name,JSON.parse(await readBlob(sha))])));
 return supplement(original,histories,compile);
}

const [langflow,releaseData]=process.argv.slice(2)
if(!langflow || !releaseData)throw Error("pass the two Git checkout paths")
const read=file=>readFileSync(new URL(file,import.meta.url),"utf8")
const manifest=JSON.parse(read("blobs.json"))
function readBlob(sha) {
 const repo=manifest[sha].repository_full_name.startsWith("langflow-ai/")?langflow:releaseData
 const data=execFileSync("git",["-C",repo,"cat-file","blob",sha],{maxBuffer:128*1024**2})
 const digest=createHash("sha1").update("blob "+data.length+"\0").update(data).digest("hex")
 if(sha!==digest)throw Error("wrong blob for "+sha)
 return data.toString()
}
const {cases}=await enriched(readBlob)
const {pool,index}=pack(cases)
if(pool!==read("pool.jsonl") || index!==read("index.json"))throw Error("fixture mismatch")

// Bounds retain the cuts of the compiled domain. "matches" operates on
// points either at a version or infinitesimally to its left or right.
function translate(pkg, mask, specs) {
  const has=i=>!!(mask & pkg.points[i][2])
  const bounds=[], terms=[]
  for(let i=0;i<pkg.points.length;++i)if(has(i)){
    const lo=i
    while(i+1<pkg.points.length && has(i+1))i++
    bounds.push([lo,i])
  }
  const format=(i,lower)=>{
    const [v,offset]=pkg.points[i]
    if(lower){
      if(offset<0)throw Error("negative offset within domain")
      return offset ? ">="+v+",!="+v : ">="+v
    }
    if(offset>0){
      const [next,d]=pkg.points[i+1]
      if(d)throw Error("no next cut")
      return "<="+next+",!="+next
    }
    return offset<0?"<="+v+",!="+v:"<="+v
  }
  if(!bounds.length)return "<0.dev0"
  const start=bounds[0][0], end=bounds.at(-1)[1]
  if(start===end && pkg.points[start][1]===0)return "=="+pkg.points[start][0]
  if(start>0)terms.push(format(start,true))
  if(end<pkg.points.length-1)terms.push(format(end,false))
  for(let j=1;j<bounds.length;j++){
    const a=bounds[j-1][1]+1,b=bounds[j][0]-1
    // Preserve wildcard gaps such as !=1.2.*.
    const [lo,loSide]=pkg.points[a], [hi,hiSide]=pkg.points[b+1]
    if(!loSide && !hiSide && /\.?dev\.?0?$/.test(lo)){
      const parts=lo.replace(/\.?dev\.?0?$/,"").split(".").map(Number)
      let wildcard
      while(parts.length){
        const next=parts.slice()
        next[next.length-1]++
        if(specs.cmp(next.join(".")+".dev0",hi)===0){
          wildcard=parts.join(".")+".*"
          break
        }
        if(parts.pop())break
      }
      if(wildcard){
        terms.push("!="+wildcard)
        continue
      }
    }
    // Other Poetry gaps may be inexpressible as a PEP 508 conjunction.
    for(let i=a;i<=b;i++){
      const [v,off]=pkg.points[i]
      if(!off)terms.push("!="+v)
    }
  }
  return [...new Set(terms)].join(",")
}

function buildSpelling(cases,specs){
  const table={},report={requirements:0,approximate:0,releasesCompared:0}
  for(const c of Object.values(cases))for(const {releases} of c.pkgs){
    for(const r of releases)for(const [q,mask,exact] of r.deps){
      const key=q+":"+mask.toString(16)
      if(key in table)continue
      const pkg=c.pkgs[q], pep=translate(pkg,mask,specs)
      const parsed=specs.parse(pep||"*")
      for(const {v,bit} of pkg.releases){
        if(specs.matches(parsed,v)!==!!(bit&mask))throw Error("release mismatch "+key)
        report.releasesCompared++
      }
      if(pep.startsWith("==")!==exact)throw Error("singleton priority changed")
      if(pkg.points.some(([v,offset,b])=>specs.matches(parsed,v,offset)!==!!(b&mask)))report.approximate++
      report.requirements++
      table[key]=pep
    }
  }
  return {table,report}
}
const spelling=JSON.stringify(buildSpelling(cases,specifiers()))+"\n"
if(read("specifiers.json")!==spelling)throw Error("specifier mismatch")
process.stdout.write("All input and output bytes match.\n")
