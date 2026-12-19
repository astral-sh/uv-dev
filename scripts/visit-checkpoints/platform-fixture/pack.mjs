
export function pack(cases) {
  const hex=x=>x.toString(16),names=Object.values(cases)[0].names,lines=new Map(),roots={}
  for(const [tag,c] of Object.entries(cases)){
    if(JSON.stringify(c.names)!==JSON.stringify(names))throw Error("inconsistent package IDs")
    roots[tag]=c.pkgs.map(({full,releases},i)=>{
      const line=JSON.stringify([names[i],hex(full),releases.map(({v,bit,gap,deps})=>[
        v,hex(bit),hex(gap),deps.map(edge=>edge.map((x,j)=>j%3===1?hex(x):j%3===2?+x:x))
      ])])
      if(!lines.has(line))lines.set(line,lines.size)
      return [lines.get(line),releases.indexOf(c.locked[i])]
    })
  }
  const matrix=Object.values(roots)
  const index=[Object.keys(roots),names.map((_,i)=>[0,1].map(col=>{
    const values=matrix.map(v=>v[i][col]);return values.every(x=>x===values[0])?values[0]:values
  }))]
  return {pool:[...lines.keys()].join("\n")+"\n",index:JSON.stringify(index)+"\n"}
}

export function unpack({pool,index}) {
  const big=x=>BigInt("0x"+x)
  const rows=pool.trimEnd().split("\n").map(line=>{
    const [name,full,rs]=JSON.parse(line)
    return {name,full:big(full),releases:rs.map(([v,bit,gap,deps])=>({
      v,bit:big(bit),gap:big(gap),deps:deps.map(edge=>edge.map((x,j)=>j%3===1?big(x):j%3===2?!!x:x))
    }))}
  })
  const [tags,matrix]=JSON.parse(index)
  return Object.fromEntries(tags.map((tag,i)=>{
    const c={names:[],pkgs:[],locked:[]}, at=col=>typeof col==="number"?col:col[i]
    for(const [p,r] of matrix){
      const pkg=rows[at(p)]
      c.names.push(pkg.name)
      c.pkgs.push(pkg)
      c.locked.push(pkg.releases[at(r)])
    }
    return [tag,c]
  }))
}