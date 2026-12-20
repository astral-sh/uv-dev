//! For sibling group configurations, try to close the new root requirements
//! under versions already preferred in the same environment. Return a complete
//! graph only if every edge and every version choice can be justified from
//! observed metadata. A miss leaves the ordinary solver checkpoint intact.
mod prefix;
mod python;
use super::{
    ForkAction, MetadataResponse, PendingFork, PubGrubDependency, PubGrubPackageInner, Range,
    Resolution, ResolutionDependencyEdge, ResolutionMode, ResolutionNodeId, ResolutionPackage,
    ResolverState,
};
use crate::pins::FilePins;
pub(super) use prefix::Action;
use rustc_hash::{FxHashMap, FxHashSet};

use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::MarkerTree;
use uv_pypi_types::{ConflictKindRef, ConflictSet};
use uv_resolver_types::PackageNodeKind;
use uv_types::InstalledPackagesProvider;

/// Preferences favor an overlapping PEP 508 marker and then the highest
/// version. Keep regions disjoint so each region contains all local rivals.
#[derive(Default)]
pub(super) struct PriorSolutions {
    pub(super) ranges: Vec<Range<Version>>,
    pub(super) prefix: prefix::Prefix,
    regions: Vec<(MarkerTree, Region)>,
}

impl PriorSolutions {
    pub(super) fn start<I: InstalledPackagesProvider>(s: &ResolverState<I>) -> Option<Box<Self>> {
        let name = s.workspace_members.first()?;
        if s.conflicts.iter().count() < 2
            || s.workspace_members.len() != 1
            || s.constraints
                .requirements()
                .chain(s.modifiers.global_overrides())
                .chain(s.modifiers.scoped_overrides())
                .next()
                .is_some()
            || s.preferences.iter().next().is_some()
            || s.options.resolution_mode != ResolutionMode::Highest
            || s.env.marker_environment().is_some()
            || s.locations.indexes().nth(1).is_some()
            || s.locations.flat_indexes().next().is_some()
            || s.recorder.is_some()
            || s.dependency_mode.is_direct()
            || s.options.torch_backend.is_some()
            || s.variants_target.is_some()
            || !s.options.artifact_environments.is_empty()
            || !s
                .requirements
                .iter()
                .all(|r| r.name == *name && r.marker.is_true())
        {
            return None;
        }
        // With only group conflicts, changing their assignment does not
        // change RequirementExpander's filters for project or package extras.
        let mut kinds = FxHashSet::default();
        for item in s.conflicts.iter().flat_map(ConflictSet::iter) {
            if item.package() != name
                || !matches!(item.as_ref().kind(), ConflictKindRef::Group(_))
                || !kinds.insert(item)
            {
                return None;
            }
        }
        Some(Box::default())
    }

    pub(super) fn observe<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        r: &Resolution<'_>,
    ) -> Option<()> {
        let marker = r.env.fork_markers()?;
        // Bound the disjointness check before considering a newly seen marker.
        if !marker.is_true()
            && !matches!(marker.kind(),uv_pep508::MarkerTreeKind::Version(m)
            if m.key()==uv_pep508::CanonicalMarkerValueVersion::PythonFullVersion && m.edges().all(|(_,k)|k.is_true() || k.is_false()))
        {
            return None;
        }
        let i = if let Some(i) = self.regions.iter().position(|(m, _)| *m == marker) {
            i
        } else {
            if self.regions.len() == 64 || self.regions.iter().any(|(m, _)| !m.is_disjoint(marker))
            {
                return None;
            }
            let region = Region {
                domain: Some(python::Domain::new(
                    marker,
                    s.python_requirement.to_marker_tree(),
                )?),
                ..Region::default()
            };
            self.regions.push((marker, region));
            self.regions.len() - 1
        };
        self.regions[i].1.observe(s, r, &self.ranges)?;
        self.prefix.observed(marker, r);
        self.ranges.clear();
        Some(())
    }

    /// Return all marker forks for this group assignment, or let uv resolve
    /// the whole group. Do not add preferences for the returned versions.
    /// Each already has a resolver preference at the same index and PEP 508
    /// marker. Changing only the conflict marker does not affect ranking.
    #[inline(never)]
    pub(super) fn finish<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        pending: &PendingFork<'_>,
    ) -> Option<Vec<Resolution<'static>>> {
        if self.regions.is_empty() || pending.state.next != pending.state.pubgrub.root_package {
            return None;
        }
        let ForkAction::Dependencies { fork, .. } = &pending.action else {
            return None;
        };
        self.prefix
            .complete(s, &fork.env, &fork.dependencies, &mut self.regions)
    }
}

type NameId = usize;
type RoleId = usize;
type NodeId = usize;

/// Bits index *observed* versions per name, unrelated to registry size.
#[derive(Default)]
struct Name {
    versions: Vec<Version>,
    roles: Vec<RoleId>,
    descending: Vec<usize>,
}
struct Role {
    name: NameId,
    nodes: Vec<Option<NodeId>>,
}

struct Node {
    identity: (ResolutionPackage, Version),
    edges: Vec<Edge>,
}
struct Edge {
    to: RoleId,
    name: NameId,
    marker: MarkerTree,
    range: Range<Version>,
    allowed: u64,
}

#[derive(Default)]
struct Region {
    domain: Option<python::Domain>,
    order: Vec<usize>,
    ids: FxHashMap<PackageName, NameId>,
    names: Vec<Name>,
    role_ids: FxHashMap<(NameId, PackageNodeKind), RoleId>,
    roles: Vec<Role>,
    nodes: Vec<Node>,
    dirty: bool,
}
impl Region {
    fn role(&mut self, name: &PackageName, kind: PackageNodeKind) -> RoleId {
        let name = *self.ids.entry(name.clone()).or_insert_with(|| {
            let id = self.names.len();
            self.names.push(Name::default());
            id
        });
        *self.role_ids.entry((name, kind)).or_insert_with(|| {
            let id = self.roles.len();
            self.roles.push(Role {
                name,
                nodes: Vec::new(),
            });
            self.names[name].roles.push(id);
            id
        })
    }

    fn compile(&mut self, deps: &[PubGrubDependency]) -> Option<Vec<Edge>> {
        let mut edges = Vec::with_capacity(deps.len());
        for dep in deps {
            let name = dep.package.name_no_root()?;
            let mut add = |kind| {
                let to = self.role(name, kind);
                let id = self.roles[to].name;
                edges.push(Edge {
                    to,
                    name: id,
                    marker: dep.package.marker(),
                    range: dep.version.clone(),
                    allowed: allowed(&dep.version, &self.names[id].versions),
                });
            };
            match &*dep.package {
                PubGrubPackageInner::Group { group, .. } => {
                    add(PackageNodeKind::Group(group.clone()));
                }
                PubGrubPackageInner::Extra { extra, .. } => {
                    add(PackageNodeKind::Extra(extra.clone()));
                    add(PackageNodeKind::Base);
                }
                PubGrubPackageInner::Package {
                    kind: PackageNodeKind::Base,
                    ..
                }
                | PubGrubPackageInner::Marker { .. } => add(PackageNodeKind::Base),
                _ => return None,
            }
        }
        Some(edges)
    }

    fn observe<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        r: &Resolution<'_>,
        ranges: &[Range<Version>],
    ) -> Option<()> {
        if ranges.len() != r.edges.len() {
            return None;
        }
        let start = self.nodes.len();
        let mut node_ids = Vec::with_capacity(r.nodes.len());
        for (pkg, v) in &r.nodes {
            let project = s.workspace_members.first() == Some(&pkg.name);
            if !project
                && (v.any_prerelease()
                    || v.is_local()
                    || pkg.url.is_some()
                    || s.urls.any_url(&pkg.name)
                    || s.indexes.contains_key(&pkg.name)
                    || !s.installed_packages.get_packages(&pkg.name).is_empty())
            {
                return None;
            }
            let role = self.role(&pkg.name, pkg.kind.clone());
            let name = &mut self.names[self.roles[role].name];
            let index = if let Some(i) = name.versions.iter().position(|x| x == v) {
                i
            } else {
                let i = name.versions.len();
                if i == 64 || (project && i > 0) {
                    return None;
                }
                name.versions.push(v.clone());
                name.descending.push(i);
                name.descending
                    .sort_unstable_by(|&i, &j| name.versions[j].cmp(&name.versions[i]));
                self.dirty = true;
                i
            };
            let choices = &mut self.roles[role].nodes;
            if choices.len() <= index {
                choices.resize(index + 1, None);
            }
            if let Some(node) = choices[index] {
                node_ids.push((node, role));
                if self.nodes[node].identity.0 != *pkg {
                    return None;
                }
                continue;
            }
            let (registered, _) = r.pins.metadata(&pkg.name, v)?;
            let response = registered.wait();
            let MetadataResponse::Found(archive) = &*response else {
                return None;
            };
            let meta = &archive.metadata;
            if meta
                .requires_dist
                .iter()
                .chain(meta.dependency_groups.values().flatten())
                .any(|r| !r.groups.is_empty())
            {
                return None;
            }
            let node = self.nodes.len();
            self.roles[role].nodes[index] = Some(node);
            node_ids.push((node, role));
            self.dirty = true;
            self.nodes.push(Node {
                identity: (pkg.clone(), v.clone()),
                edges: Vec::new(),
            });
        }
        // Group assignment affects only the root's edges in this class
        // of resolves. The metadata of a package, extra or group is fixed
        // across sibling configurations within the region. Save the ranges
        // once per node and specialize them to the region below.
        for (edge, range) in r.edges.iter().zip(ranges) {
            let Some(from) = edge.from else { continue };
            let id = node_ids[from.0].0;
            if id < start {
                continue;
            }
            if !self.domain.as_mut()?.includes(edge.marker) {
                continue;
            }
            let role = node_ids[edge.to.0].1;
            self.nodes[id].edges.push(Edge {
                to: role,
                name: self.roles[role].name,
                marker: edge.marker,
                range: range.clone(),
                allowed: 0,
            });
        }
        Some(())
    }
}
fn allowed(range: &Range<Version>, pins: &[Version]) -> u64 {
    pins.iter()
        .enumerate()
        .fold(0, |bits, (i, v)| bits | (u64::from(range.contains(v)) << i))
}

#[derive(Clone, Copy)]
struct Decision {
    possible: u64,
    picked: Option<usize>,
    wanted: bool,
}

impl Region {
    fn derive<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        env: &super::ResolverEnvironment,
        proof: &prefix::Requirements,
        deps: &[PubGrubDependency],
    ) -> Option<Resolution<'static>> {
        let project = s.workspace_members.first()?;
        let base = self.role(project, PackageNodeKind::Base);
        let path = self.nodes[self.roles[base].nodes.first().copied().flatten()?]
            .identity
            .0
            .url
            .as_deref()?;
        for dep in deps {
            if dep.package.name() != Some(project) || dep.source.explicit_index().is_some() {
                return None;
            }
            if dep.source.verbatim_url().is_some_and(|url| url != path) {
                return None;
            }
        }
        let root = self.compile(deps)?;
        if self.dirty {
            for n in &mut self.nodes {
                for edge in &mut n.edges {
                    edge.allowed = allowed(&edge.range, &self.names[edge.name].versions);
                }
            }
            let mut by_name: Vec<_> = self.ids.iter().collect();
            by_name.sort_unstable_by_key(|(k, _)| *k);
            self.order = by_name.into_iter().map(|(_, &i)| i).collect();
            self.dirty = false;
        }
        let mut names: Vec<_> = self
            .names
            .iter()
            .map(|n| Decision {
                possible: (1_u64
                    .checked_shl(u32::try_from(n.versions.len()).unwrap_or(64))
                    .unwrap_or(0))
                .wrapping_sub(1),
                picked: None,
                wanted: false,
            })
            .collect();
        let mut wanted = vec![false; self.roles.len()];
        let mut indices = vec![None; self.roles.len()];
        let mut queue = vec![root.as_slice()];
        let mut solution = Vec::new();
        loop {
            while let Some(edges) = queue.pop() {
                for e in edges {
                    wanted[e.to] = true;
                    let d = &mut names[e.name];
                    d.wanted = true;
                    d.possible &= e.allowed;
                    if d.possible == 0 {
                        return None;
                    }
                }
            }
            let mut undecided = false;
            for unique_only in [true, false] {
                for &id in &self.order {
                    let name = &self.names[id];
                    let d = names[id];
                    if !d.wanted {
                        continue;
                    }
                    if d.picked.is_none() && (!unique_only || d.possible.is_power_of_two()) {
                        // A demand for an extra or group also narrows the
                        // versions available for its package. Take the
                        // highest remaining preferred version unless its
                        // outgoing edges conflict with an earlier decision.
                        // Missing metadata does not justify a lower version.
                        'choice: for &pin in &name.descending {
                            if (1 << pin) & d.possible == 0 {
                                continue;
                            }
                            let mut wait = false;
                            for &r in &name.roles {
                                if !wanted[r] {
                                    continue;
                                }
                                let Some(node) = self.roles[r].nodes.get(pin).copied().flatten()
                                else {
                                    wait = true;
                                    continue;
                                };
                                for e in &self.nodes[node].edges {
                                    let other = names[e.name];
                                    if other.picked.is_some() && e.allowed & other.possible == 0 {
                                        continue 'choice;
                                    }
                                    wait |= other.wanted && !e.allowed & other.possible != 0;
                                }
                            }
                            if wait {
                                break;
                            }
                            names[id].possible = 1 << pin;
                            names[id].picked = Some(pin);
                            break;
                        }
                    }
                    if let Some(pin) = names[id].picked {
                        for &r in &name.roles {
                            if wanted[r] && indices[r].is_none() {
                                let node = self.roles[r].nodes.get(pin).copied().flatten()?;
                                indices[r] = Some(ResolutionNodeId(solution.len()));
                                solution.push(node);
                                queue.push(&self.nodes[node].edges);
                            }
                        }
                    } else if !unique_only {
                        undecided = true;
                    }
                }
                if !queue.is_empty() {
                    break;
                }
            }
            if queue.is_empty() {
                if undecided {
                    return None;
                }
                break;
            }
        }
        self.honors(proof, &indices, &solution)?;
        let mut nodes = Vec::with_capacity(solution.len());
        let mut edges = Vec::new();
        let mut attach = |from, now: &[Edge]| -> Option<()> {
            for e in now {
                edges.push(ResolutionDependencyEdge {
                    from,
                    to: indices[e.to]?,
                    marker: e.marker,
                });
            }
            Some(())
        };
        attach(None, &root)?;
        for id in solution {
            attach(Some(ResolutionNodeId(nodes.len())), &self.nodes[id].edges)?;
            nodes.push(self.nodes[id].identity.clone());
        }
        // Every node already has a selected artifact in the graph builder.
        Some(Resolution {
            nodes,
            edges,
            env: env.clone(),
            pins: FilePins::default(),
        })
    }
}

impl Region {
    /// Require the complete solution to satisfy all decisions and terms on its path.
    fn honors(
        &self,
        proof: &prefix::Requirements,
        indices: &[Option<ResolutionNodeId>],
        solution: &[usize],
    ) -> Option<()> {
        let get = |p: &super::PubGrubPackage| {
            let kind = match &**p {
                PubGrubPackageInner::Root(_) => return Some(&*super::MIN_VERSION),
                PubGrubPackageInner::Python(_) | PubGrubPackageInner::System(_) => return None,
                PubGrubPackageInner::Package { kind, .. } => kind.clone(),
                PubGrubPackageInner::Marker { .. } => PackageNodeKind::Base,
                PubGrubPackageInner::Extra { extra, .. } => PackageNodeKind::Extra(extra.clone()),
                PubGrubPackageInner::Group { group, .. } => PackageNodeKind::Group(group.clone()),
            };
            let name = *self.ids.get(p.name()?)?;
            let role = *self.role_ids.get(&(name, kind))?;
            Some(&self.nodes[solution[indices[role]?.0]].identity.1)
        };
        proof.accepts(get).then_some(())
    }
}
