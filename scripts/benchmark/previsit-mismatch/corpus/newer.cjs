const {compile, corpus} = require("./langflow.cjs");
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

module.exports = {enriched, releasePins};
