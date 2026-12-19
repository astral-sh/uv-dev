const {specifiers,compile}=require("./shared.cjs");
const pins = [
    ["v0.5.0","1925287022f832fd80e3041e73f802c8210c99fa","8373f387899b3e10a8bdcaab8e250b5b33a562f1"],
    ["v0.6.0","8958d0e5b4e4b0b54ad1999b8eae93ac26e6da0c","06f14dbbeb5e45971f1a69c61113688e1661ac8f"],
    ["v0.6.5","b886226f3cc1813dee99b37b38bcd3a3861e6ae6","89d0920de5e5a329606e8ee5a6134fcc6dafab1b"],
    ["v0.6.15","417d4cdd71e4e06797e0e3435392a71aaf6510e1","fc899975680ab55f2f69b89f92bcec94a13b33cb"],
    ["v0.6.19","31b75de3dbb781d83ce28caae6f9d3d66bb50a81","04dfa7a1661addf9713fa8e737978ed0651f0179"],
    ["v1.0.0","d42e6bb9ab9dfe34cf52ec19fa95354b43a0b686","c07ae2e947e332978eee0400f220447a9aa7d346"],
    ["v1.0.4","8ffb4ccf56fdd444c6f5ff9bcf555ffd660c5ddb","6773edcab53f57df8524261058f259867859a5ad"],
    ["v1.0.8","fd7abecf7040469f45d2b79cac63add9eff97b6d","752e83b8c21853450d9a900bfbf23e38a5fca455"],
    ["v1.0.12","a7dbcd08f21310a999a926f9ac0a9924f35d6432","90db2fcdcf046429091837c9d350000cbfad40c0"],
    ["v1.0.16","2e7ad01bb4589efa824c2b8fe627edd3a0f666f0","b44cfb09f879cbbb1076b53412d4a57abf9a1519"],

];

// Parser for the scalar/table/array values in these Poetry sections.
const norm=s=>s.toLowerCase().replace(/[-_.]+/g,"-");
function toml(s="") {
 const re=/\s+|#[^\n]*|"(?:[^"\\]|\\.)*"|'[^']*'|[a-zA-Z0-9_.-]+|[=\[\]{},]/gy;
 let ts=[];
 while(re.lastIndex<s.length){
  let i=re.lastIndex,m=re.exec(s);
  if(!m)throw Error("token "+s.slice(i,i+120));
  if(!/^[#\s]/.test(m[0]))ts.push(m[0]);
 }
 let j=0,unquote=x=>x?.startsWith('"')?JSON.parse(x):x?.startsWith("'")?x.slice(1,-1):x;
 function expect(x){if(ts[j++]!==x)throw Error("expected "+x)}
 function value(){
  let t=ts[j++];
  if(t==='['||t==='{'){
   let out=t==='['?[]:{},end=t==='['?']':'}';
   while(ts[j]!==end){
    if(t==='[')out.push(value());else entry(out);
    if(ts[j]!==',')break;j++;
   }
   expect(end);return out;
  }
  if(/^['"]/.test(t))return unquote(t);
  if(/^(true|false|\d+)$/.test(t))return JSON.parse(t);
  throw Error("unsupported value "+t);
 }
 function entry(out){let key=unquote(ts[j++]);expect('=');if(Object.hasOwn(out,key))throw Error(key);out[key]=value();}
 let out={};while(j<ts.length)entry(out);return out;
}
function getSection(s,k){return s.split("["+k+"]\n")[1]?.split(/\n\[/)[0]}
function markerEval(specs,env){
 let match=(s,v)=>specs.matches(specs.parse(s),v);
 let cache=new Map();
 return function marker(s,extra=""){
  if(!s)return true;
  let key=s+"\n"+extra;if(cache.has(key))return cache.get(key);
  const re=/\s+|"[^"]*"|'[^']*'|\w+|\(|\)|===?|!=|~=|<=?|>=?/gy;
  let ts=[],i=0;
  while(re.lastIndex<s.length){let m=re.exec(s);if(!m)throw Error("marker "+s);if(m[0].trim())ts.push(m[0])}
  function val(k){if(/^["']/.test(k))return k.slice(1,-1);
    if(k==="extra")return extra;if(Object.hasOwn(env,k))return env[k];throw Error(k);}
  function atom(){
   if(ts[i]==="("){i++;let x=or();if(ts[i++]!==")")throw Error(s);return x;}
   let a=ts[i++],op=ts[i++];if(op==="not")op+=" "+ts[i++];
   let b=ts[i++],x=val(a),y=val(b);
   if(a==="extra"||b==="extra"){x=norm(x);y=norm(y)}
   if(op==="in")return y.includes(x);if(op==="not in")return !y.includes(x);
   if([a,b].some(k=>/^(?:python|python_full|implementation)_version$/.test(k))){
    if(/^["']/.test(b))return match(op+y,x);
    let rev={"<":">","<=":">=",">":"<",">=":"<="};
    return match((rev[op]??op)+x,y);
   }
   if(op==="==")return x===y;if(op==="!=")return x!==y;
   throw Error("unsupported marker "+s);
  }
  function and(){let x=atom();while(ts[i]==="and"){i++;x=atom()&&x}return x}
  function or(){let x=and();while(ts[i]==="or"){i++;x=and()||x}return x}
  let ok=or();if(i!==ts.length)throw Error(s);cache.set(key,ok);return ok;
 };
}
async function platformCorpus(readBlob,env={
 python_version:"3.10",python_full_version:"3.10.16",implementation_name:"cpython",
 implementation_version:"3.10.16",os_name:"posix",sys_platform:"linux",
 platform_machine:"x86_64",platform_python_implementation:"CPython",platform_system:"Linux"
}){
 const specs=specifiers(),py=env.python_full_version;
 const matches=(s,v)=>specs.matches(specs.parse(s),v),marker=markerEval(specs,env);
 const tags={},records={},validation={},gaps=new Set();
 const proxy=(name,extra)=>extra?name+"["+extra+"]":name;
 function remember(name,v,deps){
  let id=name+"@"+v,ds=[...new Map(deps.map(d=>[JSON.stringify(d),d])).values()]
    .sort((a,b)=>a<b?-1:a>b?1:0);
  if(records[id]&&JSON.stringify(records[id].deps)!==JSON.stringify(ds))
    throw Error("inconsistent "+id+" "+JSON.stringify([records[id].deps,ds]));
  records[id]={name,v,deps:ds};
 }
 for(const [tag,p,l] of pins){
  const project=await readBlob(p),lock=await readBlob(l);
  const local="langflow-base-"+norm(tag),alias=n=>n==="langflow-base"?local:n;
  const available={};
  function edges(table){
   return Object.entries(table).flatMap(([name,d])=>[d].flat().map(a=>{
    let v=typeof a==="string"?{version:a}:{...a},n=norm(name);
    for(let k in v)if(!"version extras markers python platform optional path develop allow-prereleases".split(" ").includes(k))throw Error(name+"."+k);
    if(v.path){
     if(n!=="langflow-base"||!available[local])throw Error(name+" path");
     v.version="=="+available[local][0].v;
    }
    return {...v,n:alias(n)};
   }));
  }
  function enabled(e,extra,set){
   if(e.optional&&!set?.has(e.n))return false;
   return (!e.python||matches(e.python,py))&&(!e.platform||e.platform===env.sys_platform)&&marker(e.markers,extra);
  }
  function expand(e){
   if(!e.version)throw Error("no version of "+e.n);
   return (e.extras?.length?e.extras.map(norm):[""]).map(x=>[proxy(e.n,x),e.version]);
  }
  function readPackage(s){
   let h=toml(s.split(/\nfiles\s*=|\n\[/)[0]),n=alias(norm(h.name)),v=h.version;
   if(!matches(h["python-versions"],py)||!marker(h.markers))return;
   let deps=edges(toml(getSection(s,"package.dependencies")));
   let extras=Object.fromEntries(Object.entries(toml(getSection(s,"package.extras")))
     .map(([k,a])=>[norm(k),new Set(a.map(x=>alias(norm(x.match(/^[\w.-]+/)[0]))))]));
   let base=deps.filter(d=>enabled(d,"")).flatMap(expand);
   (available[n]??=[]).push({n,v,deps,base,extras});
   remember(n,v,base);
  }
  for(const s of lock.split(/^\[\[package\]\]$/m).slice(1))readPackage(s);
  const direct=toml(getSection(project,"tool.poetry.dependencies"));
  if(!direct.python||!matches(direct.python,py))throw Error("project Python: "+tag);
  delete direct.python;
  const root=edges(direct).filter(e=>enabled(e,"")).flatMap(expand);
  let queue=root.slice(),selected={},prior={},waiting=[],constraints={};
  while(queue.length){
   let [p,spec]=queue.shift(),[,n,extra=""]=p.match(/^([^\[]+)(?:\[(.*)\])?$/);
   (constraints[n]??=new Set()).add(spec);
   let valid=v=>[...constraints[n]].every(s=>matches(s,v));
   let options=selected[n]?[selected[n]]:available[n]??[];
   options=options.filter(a=>valid(a.v));
   if(!options.length)throw Error("unsatisfied "+JSON.stringify([tag,p,[...constraints[n]],available[n]?.map(x=>x.v)]));
   if(options.length>1){waiting.push([p,spec]);continue;}
   if(prior[p])continue;
   let a=options[0];selected[n]=a;prior[p]=a.v;
   let edgesToAdd=a.base;
   if(extra){
    const named=a.extras[extra];
    if(!named)gaps.add(p+"@"+a.v+" undeclared");
    for(let q of named??[])if(!a.deps.some(d=>d.n===q))
      gaps.add(p+"@"+a.v+" omits "+q);
    edgesToAdd=[[n,"=="+a.v],...a.deps.filter(d=>!enabled(d,"")&&enabled(d,extra,named)).flatMap(expand)];
    remember(p,a.v,[[n,"=="+a.v],[p+"#","=="+a.v]]);
    remember(p+"#",a.v,edgesToAdd.slice(1));
    prior[p+"#"]=a.v;
   }
   queue.push(...waiting,...edgesToAdd);waiting=[];
  }
  if(waiting.length)throw Error("ambiguous "+JSON.stringify([tag,waiting]));
  tags[tag]={root,locked:Object.fromEntries(Object.entries(prior).map(([p,v])=>[p,[v]]))};
  validation[tag]={$root:"1",...prior};
 }
 return {cases:compile(records,tags,specs),validation,records,tags,gaps};
}
async function aligned(readBlob) {
 const platforms=[
   ["linux","Linux","posix","x86_64"], ["linux","Linux","posix","aarch64"],
   ["darwin","Darwin","posix","x86_64"], ["darwin","Darwin","posix","arm64"],
   ["win32","Windows","nt","AMD64"], ["win32","Windows","nt","ARM64"],
 ];
 const inputs=[];
 for(const [sys_platform,platform_system,os_name,platform_machine] of platforms)
   inputs.push(await platformCorpus(readBlob,{
     sys_platform,platform_system,os_name,platform_machine,
     python_version:"3.10",python_full_version:"3.10.16",implementation_name:"cpython",
     implementation_version:"3.10.16",platform_python_implementation:"CPython",
   }));
 // Establish identical name IDs and comparison cuts in each environment.
 // Keep the actual available versions and dependencies environment-specific.
 const cuts=new Map(),add=d=>cuts.set(JSON.stringify(d),d);
 for(const {records,tags} of inputs) {
   for(const {name,v,deps} of Object.values(records)) {
     add([name,"=="+v]); deps.forEach(add);
   }
   for(const {root} of Object.values(tags)) root.forEach(add);
 }
 const placeholder={name:"!cuts",v:"1",deps:[...cuts.values()]};
 let schema;
 for(const data of inputs){
   data.cases=compile({"!cuts@1":placeholder,...data.records},data.tags,specifiers());
   const {names,pkgs}=Object.values(data.cases)[0];
   const next=JSON.stringify([names,pkgs.map(p=>p.points?.map(([v,o])=>[v,o]))]);
   schema??=next;
   if(schema!==next)throw Error("incompatible encoding");
 }
 return inputs;
}

module.exports={platformCorpus,aligned};
