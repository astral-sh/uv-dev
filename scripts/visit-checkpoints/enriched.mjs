// SPDX-License-Identifier: MPL-2.0
import {traceCase,replay,stripped} from "./fixtures/simulate.mjs"
import {variants,assert} from "./history.mjs"
import {runTree,stress,splitTrace,randomTrees} from "./forks.mjs"
import {dispatch} from "./source.mjs"

function depthStudy(cases,workloads){
  const values=row=>columnNames.map(([group,col])=>group?row[group][col]:row[col])
  const groups=[...variants,"journal","overflow"]
  const ref=runTree([{actions:[]}])
  const columnNames=[
    ...Object.keys(ref).filter(k=>!groups.includes(k)).map(k=>["",k]),
    ...groups.flatMap(g=>Object.keys(ref[g]).map(k=>[g,k]))
  ]

  const linear=[]
  for(const {tag,upgrade} of workloads){
    const graphs=[false,true].map(retain=>{
      const t=traceCase(cases[tag],tag,upgrade,retain),r=splitTrace(t,1,1)
      assert(r.stock.choices===t.stats.attempts)
      assert(r.stock.batchStarts===replay(stripped(t),"stock").batches.length)
      return values(r)
    })
    linear.push([tag,upgrade,...graphs])
  }
  const t=traceCase(cases["v0.6.5"],"v0.6.5",null,false)
  const sensitivity=[0,.25,.5,.75,1].flatMap(at=>[2,4,16].map(n=>[at,n,values(splitTrace(t,at,n))]))
  return {dispatch,columnNames,nested:randomTrees(),stress:values(stress()),linear,sensitivity}
}

export {depthStudy}
