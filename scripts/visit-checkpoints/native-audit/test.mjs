// SPDX-License-Identifier: MPL-2.0
import {report,compare} from "./reader.mjs"

function check(ok) { if(!ok) throw Error("assertion failed") }
function fails(fn,expected) {
  try { fn() } catch(e) { if(e.message.includes(expected)) return; throw e }
  throw Error("expected "+expected)
}

function rows(variant) {
  const backend="query 1 backend true implicit"
  const direct="query 2 binding true url"
  const proxy="query 2 helper false index"
  const clone=counts=>"clone "+(variant==="stock"?counts:"0 0 0")
  return [
    "begin "+variant,"roots 1","enter 0","move","env None",
    "query 0 - false implicit","search 0","attempt 0 0","outcome added",
    ...Array.from({length:5},(_,i)=>[
      backend,"search "+i,"registry-pick "+i+" "+i,"attempt "+i+" "+i,
      "outcome "+(i%2?"unavailable":"python")
    ]).flat(),
    backend,"search 5","registry-pick 5 1+cpu","version-fork","exit 2",

    "enter 1",clone("5 1 2"),"env Linux",
    backend,"initial","attempt 0 0","outcome added",
    backend,"search 6","registry-pick 0 0","batch backend 5","attempt 0 0","outcome replay",
    backend,"hit 6","attempt 0 0.0","outcome replay",
    "direct","propagation","auto 4 2","manual 2 1","manual 1 1",
    direct,"search 7","attempt 1 1","outcome split","exit 2",
    "enter 2",clone("6 3 1"),"direct","env Linux-old",
    direct,"search 7","attempt 1 1.0","outcome replay","exit 0",
    "enter 1","move","env Linux-new","exit 0",

    // An interned ID has been reused in a sibling. The previous sibling's
    // dependency insertions and batch schedule must not be visible.
    "enter 0","move","env Windows",
    backend,"search 0","registry-pick 0 0","batch backend 5","attempt 0 0","outcome python",
    proxy,"search 0","registry-pick 1 1","attempt 1 1","outcome added",
    proxy,"search 0","registry-pick 2 2","rejected 2 2",
    "query 3 - false implicit","search 8","empty",
    "exit 0","end ok"
  ]
}
const encode=(rows,tid=1)=>rows.map(s=>"UV_HISTORY\t381\tThreadId("+tid+")\t"+s.replaceAll(" ","\t"))
const asLog=rows=>encode(rows).join("\n")
const parse=events=>report(asLog(events))
const stock=rows("stock"),combined=rows("combined")
const a=parse(stock),b=parse(combined)
compare(a,b)
const [r]=a
check(r.distinctCandidatePairs===9 && r.distinctQueriedNames===3)
check(r.fastPaths===3 && r.batches===2 && r.branches.length===5)
check(r.observedCopies.tried===11 && r.observedCopies.dependencies===4 && r.observedCopies.selections===3)
check(JSON.stringify(b[0].stockEquivalent)===JSON.stringify(r.observedCopies))
check(Object.values(b[0].observedCopies).every(n=>!n))
check(r.automatic.levels===2 && r.manual.calls===2 && r.manual.effective===1)
check(r.allNodes.queries===16 && r.namedNodes.queries===14)

const tiny=v=>["begin "+v,"roots 3",
  ...[2,1,0].flatMap(i=>["enter "+i,"move","env "+i,"exit 0"]),"end ok"]
function interleave(first,second) {
  const x=encode(first), y=encode(second,2)
  return report(Array.from({length:Math.max(x.length,y.length)},(_,i)=>
    [x[i],"other output",y[i]].filter(Boolean).join("\r\n")).join("\r\n"))
}
compare(interleave(stock,tiny("stock")),interleave(tiny("combined"),combined))
compare(parse(stock.concat(stock)),parse(combined.concat(combined)))
for(let i=1;i<stock.length;i++) {
  check(parse(stock.slice(0,i))[0].status==="truncated")
  check(parse([...stock.slice(0,i),"end error"])[0].status==="error")
}
function replace(array,from,to) {
  check(array.includes(from))
  const x=array.slice()
  x.splice(array.indexOf(from),1,...(to?[to]:[]))
  return x
}
for(const [original,mutation,msg] of [
  ["clone 5 1 2","clone 5 1 0","reconstructed"],
  ["move","clone 0 0 0","sibling"],
  ["move",null,"unexpected"],
  ["auto 4 2","auto 2 4","unexpected"],
  ["batch backend 5",null,"batch mismatch"],
  ["batch backend 5","batch backend 6","batch mismatch"],
  ["outcome replay","outcome added","fast path"],
  ["hit 6","search 6","cache mismatch"],
  ["attempt 0 0.0","attempt 2 2","unexpected"],
  ["enter 2","enter 1","unexpected"],
  ["roots 1","roots -1","integer"],
  ["env None","env","malformed"]
]) fails(()=>parse(replace(stock,original,mutation)),msg)
for(const s of ["direct","propagation","registry-pick 5 1+cpu","auto 4 2","manual 2 1"])
  fails(()=>compare(a,parse(replace(combined,s,null))),"differing event")
fails(()=>compare(a,parse(combined.slice(0,-1))),"unexpected")
fails(()=>compare(a,parse(combined.concat(combined))),"number of solves")
fails(()=>parse([]),"no solve")
fails(()=>parse(stock.slice(1)),"solve start")
