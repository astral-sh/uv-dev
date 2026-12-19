'use strict';

// This reader accepts the canonical lock layout at the published inputs.
// The model merges versions and markers into one dependency graph per name.
function graph(lock) {
  const edges = new Map(), roots = new Set(), names = new Set();
  for (const pkg of lock.split(/^\[\[(?:package|distribution)\]\]\s*$/m).slice(1)) {
    const name = /^name = "([^"]+)"$/m.exec(pkg)[1];
    const src = /^source = \{ (.+) \}$/m.exec(pkg)[1];
    let deps = edges.get(name);
    if (!deps) edges.set(name, deps = new Set());
    if (/^(editable|virtual|directory|git|url) =/.test(src)) roots.add(name);
    else if (src === 'registry = "https://pypi.org/simple"') names.add(name);
    else throw Error('unsupported source ' + src);
    let table = '';
    for (const line of pkg.split('\n')) {
      if (line.startsWith('[')) table = line;
      if (!table || /^\[(?:package|distribution)\.(optional-dependencies|dev-dependencies)\]/.test(table)) {
        for (const m of line.matchAll(/\{ name = "([^"]+)"/g)) deps.add(m[1]);
      }
    }
  }
  if (!roots.size || !names.size) throw Error('expected a project and PyPI dependencies');
  for (const ds of edges.values()) for (const d of ds) if (!edges.has(d)) throw Error(d);
  for (const r of roots) if (names.has(r)) throw Error('ambiguous ' + r);
  const direct = new Set();
  for (const r of roots) for (const d of edges.get(r)) if (names.has(d)) direct.add(d);
  for (const r of roots) edges.delete(r);
  for (const ds of edges.values()) for (const d of ds) if (!names.has(d)) ds.delete(d);
  edges.set('', direct);
  return edges;
}

// p[i] is the decision that first reveals i in a breadth-first solve.
function order(g, permute = xs => xs) {
  const names = [''], p = [0], seen = new Set(names);
  for (let i = 0; i < names.length; i++) {
    for (const x of permute([...g.get(names[i])])) if (!seen.has(x)) {
      names.push(x);
      p.push(i);
      seen.add(x);
    }
  }
  return {names, p};
}

// Each Simple fetch costs one round. In cold mode the metadata fetch costs
// another round and must follow both parent expansion and Simple completion.
// A hinted Simple fetch starts at the root. Edges i-1 -> i serialize decisions.
// We only offer hints for transitive names, so the Simple RTT is fully hidden
// in the uncapacitated model. Its parent cannot finish before that RTT.
function schedule(p, hints, cold) {
  const cost = p.map((_, i) => (cold ? 2 : 1) - Number(hints.has(i)));
  const t = [0], n = p.length - 1;
  for (let i = 1; i <= n; i++) t[i] = Math.max(t[i - 1], t[p[i]] + cost[i]);
  return {cost, t};
}

// Find the fewest Simple pages that intersect every longest path. Only tight
// edges can belong to a longest path from 0 to n. Removable dependency edges
// have capacity 1. Sequence edges, direct fetches and used hints are permanent.
// Prefer cuts close to n. Those requests have more slack at startup.
function plan({names, p}, budget) {
  const n = p.length - 1, hints = new Set(), steps = [];
  while (n && hints.size < budget) {
    const {cost, t} = schedule(p, hints, false);
    const incident = p.map(() => []), edges = [];
    const add = (u, v, cap, removable) => {
      incident[u].push(edges.length);
      edges.push({u, v, cap, removable});
      incident[v].push(edges.length);
      edges.push({u:v, v:u, cap:0, removable:false});
    };
    const remaining = budget - hints.size;
    for (let i = 1; i <= n; i++) {
      if (t[i - 1] === t[i]) add(i - 1, i, remaining + 1, false);
      if (t[p[i]] + cost[i] === t[i]) {
        const removable = p[i] !== 0 && !hints.has(i);
        add(p[i], i, removable ? 1 : remaining + 1, removable);
      }
    }
    // Send unit flows. A budget k limits searches to k+1 augmentations
    // across completed cuts and the final over-budget cut.
    let flow = 0;
    for (;;) {
      const q = [n], prev = new Int32Array(p.length).fill(-1);
      prev[n] = -2;
      for (let h = 0; h < q.length && prev[0] === -1; h++) {
        for (const j of incident[q[h]]) {
          const {v} = edges[j];
          if (prev[v] === -1 && edges[j ^ 1].cap) {
            q.push(v);
            prev[v] = j ^ 1;
          }
        }
      }
      if (prev[0] === -1) {
        const cut = edges.filter(e => e.removable && prev[e.u] === -1 && prev[e.v] !== -1);
        if (!cut.length || cut.length !== flow) throw Error('invalid cut');
        const group = cut.map(e => e.v).sort((a, b) => a - b);
        for (const i of group) hints.add(i);
        steps.push(group.map(i => names[i]));
        break;
      }
      if (++flow > remaining) return steps;
      for (let i = 0; i !== n;) {
        const j = prev[i];
        edges[j].cap--;
        edges[j ^ 1].cap++;
        i = edges[j].v;
      }
    }
  }
  return steps;
}

module.exports = {graph, order, plan, schedule};
