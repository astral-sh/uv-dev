// SPDX-License-Identifier: MPL-2.0
import {readFileSync} from "node:fs"

function splitArms(resolver) {
  const block=resolver.split("                match forked_deps {")[1].split("\n                }\n")[0]
  return [...block.matchAll(/^                    ForkedDependencies::(\w+)([\s\S]*?)(?=^                    ForkedDependencies::|(?![\s\S]))/gm)]
}
function dispatchFromSource(resolver,history){
  if(!resolver.includes("visit.record(next_package, &forked_deps);\n                match forked_deps {"))
    throw Error("missing common recording point")
  const cases=splitArms(resolver).map(([,name])=>name)
  const block=history.split("let visit = match outcome {")[1].split("\n        };")[0]
  const dispatch={}
  for(const [,patterns,body] of block.matchAll(/^            (ForkedDependencies::.*?) => \{([\s\S]*?)^            }/gm)){
    const tried=body.includes("Visit::Tried"),added=body.includes("Visit::DependenciesAdded")
    if(tried===added || (tried && !body.includes("if base_name(node).is_none()")))throw Error("unsupported outcome")
    for(const [,name] of patterns.matchAll(/ForkedDependencies::(\w+)/g))dispatch[name]=tried?"tried":"added"
  }
  if(Object.keys(dispatch).length!==cases.length || cases.some(k=>!dispatch[k]))throw Error("unmodeled outcome")
  return dispatch
}


const rust=file=>readFileSync(new URL("../../crates/uv-resolver/src/resolver/"+file+".rs",import.meta.url),"utf8")
const resolver=rust("mod")
const dispatch=dispatchFromSource(resolver,rust("visit_history"))
// Fail if the checkpoint lifetime needs to be modeled again.
for(const [snippet,n] of [
  ["history.protect(",1],
  ["history.checkpoint()",3],
  ["current_state.visit_checkpoint = checkpoint;",2],
  ["history.rewind(next.state.visit_checkpoint)",1],
  ["selected_versions.clear()",1],
  ["self.selected_versions",0]
]){
  if(resolver.split(snippet).length!==n+1)throw Error("inspect changed resolver call sites")
}
export {dispatch}
