//! Reuse independently solved conflict groups without changing the order of the solve.
//!
//! If one set of mutually exclusive groups only changes the requirements on a
//! leaf package, its version can be solved independently of the other choices.
//! After the local decisions in each root fork, look for two completed forks.
//! One must match the requested leaf groups, the other must match the remaining
//! groups, and both must have solved the entire pending PEP 508 environment without a conflict.
//!
//! The leaf has no dependencies, and no registry candidate may depend on it.
//! Its decisions can interleave with the main side's decisions, but cannot
//! narrow their ranges or reorder them. The same group choices, PEP 508
//! markers and version preferences therefore produce the same selections
//! on each side. Discard that side's cached answers whenever a completed
//! fork adds a preference. Local decisions still run in every region since
//! they can observe changes to a source directory.
//!
//! Check the cut on every metadata read. A release rejected because it requires
//! another version of the leaf invalidates the decomposition even if none of the
//! edges in the final solution cross the cut.
//!
//! For each hit, activate previously selected distributions and dependencies
//! under the new fork marker and contribute the resulting preferences to later
//! forks. On a miss we still have the original pending fork to solve.
use super::add_edge;
use crate::preferences::Preferences;
use crate::resolution::{AnnotatedDist, ResolutionGraphBuilder, ResolutionGraphNode};
use crate::resolver::ResolutionDependencyEdge;
use crate::resolver::ResolverEnvironment;
use crate::universal_marker::{ConflictMarker, UniversalMarker};
use petgraph::graph::NodeIndex;
use rustc_hash::{FxHashMap, FxHashSet};
use std::{collections::hash_map::Entry, mem::size_of};
use uv_distribution::Metadata;
use uv_distribution_types::{Requirement, RequirementSource};
use uv_normalize::PackageName;
use uv_pep508::MarkerTree;
use uv_pypi_types::{ConflictItem, ConflictKindRef, Conflicts};
use uv_resolver_types::PackageNodeKind;

// Cap allocations between preference changes when most environments are unique.
const MAX_SELECTION_BYTES: usize = 4 * 1024 * 1024;

type Edge = (NodeIndex, NodeIndex, MarkerTree);

fn distribution<'g>(out: &'g ResolutionGraphBuilder<'_>, index: NodeIndex) -> &'g AnnotatedDist {
    // Both sides are assembled from Resolution::nodes, which excludes the graph root.
    let ResolutionGraphNode::Dist(d) = &out.graph[index] else {
        unreachable!("selection contains the graph root");
    };
    d
}

#[derive(Default, PartialEq, Eq)]
struct Selection {
    nodes: Vec<NodeIndex>,
    edges: Vec<Edge>,
}

/// When preferences learn a new pin, discard answers that predate it.
#[derive(Default)]
struct Side {
    learned: FxHashSet<(NodeIndex, MarkerTree)>,
    groups: Vec<ConflictItem>,
    answers: FxHashMap<(u64, MarkerTree), Selection>,
    bytes: usize,
}

impl Side {
    fn new(groups: impl Iterator<Item = ConflictItem>) -> Self {
        Self {
            groups: groups.collect(),
            ..Self::default()
        }
    }

    // Preferences::ranked compares PEP 508 markers, so the initial pins have
    // the same rank for environments with the same key. New pins invalidate
    // earlier answers in record().
    // Require every group to be decided. Never conflate unspecified and excluded.
    fn key(&self, env: &ResolverEnvironment) -> Option<(u64, MarkerTree)> {
        let choices = self.groups.iter().try_fold(0, |mask, item| {
            Some((mask << 1) | u64::from(env.group_choice(item)?))
        })?;
        Some((choices, env.fork_markers()?))
    }

    fn forget(&mut self) {
        self.answers.clear();
        self.bytes = 0;
    }

    fn record(
        &mut self,
        env: &ResolverEnvironment,
        offer: bool,
        out: &ResolutionGraphBuilder<'_>,
        project: &PackageName,
        mut result: Selection,
    ) -> Option<()> {
        let original = env.try_universal_markers()?;
        let mut learned = false;
        for i in &result.nodes {
            // Group nodes refer to the same local project. A new group
            // cannot introduce a new version preference for the project.
            if distribution(out, *i).name != *project {
                learned |= self.learned.insert((*i, original.pep508()));
            }
        }
        if learned {
            self.forget();
            return (self.learned.len() <= 8192).then_some(());
        }
        if !offer {
            if let Some(key) = self.key(env) {
                self.answers.remove(&key);
            }
            return Some(());
        }
        let key = self.key(env)?;
        result.nodes.sort_unstable();
        result.nodes.dedup();
        result.edges.sort_unstable_by_key(|&(a, b, _)| (a, b));
        result.edges.dedup();
        match self.answers.entry(key) {
            Entry::Occupied(a) => (*a.get() == result).then_some(()),
            Entry::Vacant(a) => {
                self.bytes += size_of::<Selection>()
                    + result.edges.capacity() * size_of::<Edge>()
                    + result.nodes.capacity() * size_of::<NodeIndex>();
                if self.bytes > MAX_SELECTION_BYTES {
                    return None;
                }
                a.insert(result);
                Some(())
            }
        }
    }
}

struct Partition {
    leaf: PackageName,
    main_side: Side,
    leaf_side: Side,
    project: PackageName,
}

fn plain(r: &Requirement) -> bool {
    matches!(r.source, RequirementSource::Registry { index: None, .. }) && r.groups.is_empty()
}

impl Partition {
    fn discover(
        meta: &Metadata,
        project: &PackageName,
        axes: &[Vec<ConflictItem>],
    ) -> Option<Self> {
        let groups = &meta.dependency_groups;

        // All requirements are registry dependencies. Self-references can enable
        // other groups or extras and would need a separate independence check.
        if !meta
            .requires_dist
            .iter()
            .chain(groups.values().flatten())
            .all(|r| plain(r) && &r.name != project)
        {
            return None;
        }

        for (n, axis) in axes.iter().enumerate() {
            let requirements = |item: &ConflictItem| {
                if let ConflictKindRef::Group(group) = item.as_ref().kind() {
                    groups.get(group)
                } else {
                    None
                }
            };
            let Some(first) = axis.first().and_then(requirements).and_then(|r| r.first()) else {
                continue;
            };
            let leaf = &first.name;
            if !axis.iter().all(|item| {
                requirements(item).is_some_and(|deps| {
                    !deps.is_empty()
                        && deps
                            .iter()
                            .all(|r| &r.name == leaf && r.extras.is_empty() && r.marker.is_true())
                })
            }) {
                continue;
            }
            let rest = || {
                axes.iter()
                    .enumerate()
                    .filter(|(k, _)| *k != n)
                    .flat_map(|(_, a)| a)
            };
            if groups
                .values()
                .flatten()
                .any(|r| &r.name == leaf && (!r.extras.is_empty() || !r.marker.is_true()))
                || meta.requires_dist.iter().any(|r| &r.name == leaf)
                || !rest().all(|item| {
                    requirements(item).is_some_and(|rs| rs.iter().all(|r| &r.name != leaf))
                })
            {
                continue;
            }
            return Some(Self {
                leaf: leaf.clone(),
                main_side: Side::new(rest().cloned()),
                leaf_side: Side::new(axis.iter().cloned()),
                project: project.clone(),
            });
        }
        None
    }

    fn record(
        &mut self,
        start: &ResolverEnvironment,
        can_offer: bool,
        out: &ResolutionGraphBuilder<'_>,
        indices: &[NodeIndex],
        edges: &[ResolutionDependencyEdge],
        env: &ResolverEnvironment,
    ) -> Option<()> {
        let mut main = Selection::default();
        let mut leaf = Selection::default();
        let mut roles = Vec::with_capacity(indices.len());
        for &i in indices {
            let d = distribution(out, i);
            let belongs = |side: &Side| {
                side.groups.iter().any(|item| {
                    matches!((item.as_ref().kind(),&d.kind),
                    (ConflictKindRef::Group(a),PackageNodeKind::Group(b)) if a==b)
                })
            };
            let owner = if d.name == self.project {
                (!belongs(&self.leaf_side), !belongs(&self.main_side))
            } else {
                (d.name != self.leaf, d.name == self.leaf)
            };
            roles.push(owner);
            if owner.0 {
                main.nodes.push(i);
            }
            if owner.1 {
                leaf.nodes.push(i);
            }
        }
        for e in edges {
            let (a, b) = roles[e.to.0];
            let (c, d) = e.from.map_or((true, true), |f| roles[f.0]);
            let edge = (
                e.from.map_or(out.root_index, |f| indices[f.0]),
                indices[e.to.0],
                e.marker,
            );
            if !(a && c || b && d) {
                return None;
            }
            if a && c {
                main.edges.push(edge);
            }
            if b && d {
                leaf.edges.push(edge);
            }
        }

        let whole = can_offer && start.try_universal_markers()? == env.try_universal_markers()?;
        self.main_side
            .record(env, whole, out, &self.project, main)?;
        self.leaf_side.record(env, whole, out, &self.project, leaf)
    }
}

struct Components {
    active: Option<ResolverEnvironment>,
    can_offer: bool,
    project: PackageName,
    axes: Vec<Vec<ConflictItem>>,
    partition: Option<Partition>,
}

impl Components {
    fn new(conflicts: &Conflicts, project: &PackageName) -> Option<Box<Self>> {
        let mut seen = FxHashSet::default();
        let mut axes = Vec::new();
        for set in conflicts.iter() {
            if !set.iter().all(|i| {
                seen.insert(i)
                    && i.package() == project
                    && matches!(i.as_ref().kind(), ConflictKindRef::Group(_))
            }) {
                return None;
            }
            axes.push(set.iter().cloned().collect());
        }
        (axes.len() >= 2 && seen.len() <= 64).then(|| {
            Box::new(Self {
                project: project.clone(),
                axes,
                active: None,
                can_offer: false,
                partition: None,
            })
        })
    }

    /// Inspect each candidate before filtering its dependencies by environment.
    /// A rejected candidate can constrain the choice just as a selected one does.
    #[inline(never)]
    fn inspect(&mut self, name: &PackageName, metadata: &Metadata) -> Option<()> {
        if name == &self.project {
            if self.partition.is_none() {
                self.partition = Some(Partition::discover(metadata, name, &self.axes)?);
            }
        } else {
            let p = self.partition.as_ref()?;
            let mut requirements = metadata
                .requires_dist
                .iter()
                .chain(metadata.dependency_groups.values().flatten());
            if name == &p.leaf {
                if requirements.next().is_some() {
                    return None;
                }
            } else if requirements.any(|r| r.name == self.project || r.name == p.leaf || !plain(r))
            {
                return None;
            }
        }
        Some(())
    }

    fn lookup(
        &self,
        env: &ResolverEnvironment,
    ) -> Option<(&Selection, &Selection, UniversalMarker)> {
        let p = self.partition.as_ref()?;
        let main = p.main_side.answers.get(&p.main_side.key(env)?)?;
        let leaf = p.leaf_side.answers.get(&p.leaf_side.key(env)?)?;
        let region = env.try_universal_markers()?;
        Some((main, leaf, region))
    }

    #[inline(never)]
    fn replay(
        &self,
        env: &ResolverEnvironment,
        output: &mut ResolutionGraphBuilder<'_>,
        learn: &mut Preferences,
    ) -> bool {
        let Some((main, leaf, region)) = self.lookup(env) else {
            return false;
        };
        for i in main.nodes.iter().chain(
            leaf.nodes
                .iter()
                .filter(|i| main.nodes.binary_search(i).is_err()),
        ) {
            let d = distribution(output, *i);
            learn.insert_fork(d.name.clone(), d.dist.index().cloned(), region, &d.version);
        }
        for &(from, to, clause) in main.edges.iter().chain(&leaf.edges) {
            add_edge(
                &mut output.graph,
                from,
                to,
                UniversalMarker::new(clause, ConflictMarker::TRUE),
                region,
            );
        }
        output.fork_markers.push(region);
        tracing::debug!("Reused independent conflict groups for {env}");
        true
    }
}

/// Collect evidence while the solver visits candidates and emits solved forks.
#[derive(Default)]
pub(crate) struct ComponentCache(Option<Box<Components>>);

impl ComponentCache {
    pub(crate) fn new(conflicts: &Conflicts, project: &PackageName) -> Self {
        Self(Components::new(conflicts, project))
    }
    pub(crate) fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub(crate) fn enter(&mut self, env: &ResolverEnvironment) -> bool {
        self.0.as_mut().is_some_and(|cache| {
            cache.active = Some(env.clone());
            cache.can_offer = true;
            true
        })
    }

    pub(crate) fn complete(
        &self,
        env: &ResolverEnvironment,
        output: &mut ResolutionGraphBuilder<'_>,
        preferences: &mut Preferences,
    ) -> bool {
        self.0
            .as_ref()
            .is_some_and(|cache| cache.replay(env, output, preferences))
    }

    /// A later backjump could undo a local decision. Another region must
    /// still make any resulting source checks by running the ordinary solve.
    pub(crate) fn stop_offering(&mut self) {
        if let Some(c) = &mut self.0 {
            c.can_offer = false;
        }
    }

    pub(crate) fn initial(&mut self) {
        if let Some(c) = &mut self.0 {
            // Each seed region may impose extra or group filters outside
            // the two declared axes. Only borrow within that region.
            if let Some(p) = &mut c.partition {
                p.leaf_side.forget();
                p.main_side.forget();
            }
            c.active = None;
        }
    }

    pub(crate) fn inspect(&mut self, name: &PackageName, metadata: &Metadata) {
        if let Some(cache) = &mut self.0
            && cache.inspect(name, metadata).is_none()
        {
            self.0 = None;
        }
    }

    pub(super) fn record(
        &mut self,
        out: &ResolutionGraphBuilder<'_>,
        indices: &[NodeIndex],
        edges: &[ResolutionDependencyEdge],
        env: &ResolverEnvironment,
    ) {
        if let Some(cache) = &mut self.0
            && let Some(start) = &cache.active
            && cache
                .partition
                .as_mut()
                .and_then(|p| p.record(start, cache.can_offer, out, indices, edges, env))
                .is_none()
        {
            self.0 = None;
        }
    }
}
