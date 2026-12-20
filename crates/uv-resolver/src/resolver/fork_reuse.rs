//! Some dependency groups in a conflict set share pinned dependencies. When
//! an entire subgraph can use its pins, each incoming requirement only needs
//! to be checked against the pinned version at its destination. Keep those
//! edges to restore the graph and its chosen files after a successful solve.
//!
//! If any incoming requirement, source or later partition invalidates this
//! reduction, solve the original fork to preserve selection and diagnostics.

use super::{
    DependencySource, ForkAction, ForkState, Identifier, PendingFork, PubGrubDependency,
    PubGrubPackage, Range, Resolution, ResolutionMode, ResolverEnvironment, ResolverState,
    VersionsResponse,
};
use crate::candidate_selector::VersionChoiceKind;
use pubgrub::Id;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::{CanonicalMarkerValueVersion, MarkerTree, MarkerTreeKind};
use uv_pypi_types::{ConflictKindRef, ConflictSet};
use uv_types::InstalledPackagesProvider;

type Edge = (PubGrubPackage, Range<Version>);
struct Release<'index> {
    name: PackageName,
    version: Version,
    dependencies: Rc<[Edge]>,
    // Proxies get their file pin from the base package that they require.
    file: Option<crate::pins::RegisteredFile<'index>>,
}
type Edges = FxHashMap<Id<PubGrubPackage>, Vec<(Id<PubGrubPackage>, Range<Version>)>>;

#[derive(Default)]
pub(super) struct PinnedDependencies<'index> {
    pins: FxHashMap<PackageName, Version>,
    scopes: FxHashMap<MarkerTree, Region<'index>>,
    ready: FxHashSet<PackageName>,
}

#[derive(Default)]
struct Region<'index> {
    nodes: FxHashMap<PubGrubPackage, Rc<Release<'index>>>,
    closed: Option<Rc<ClosedSubgraph<'index>>>,
}

struct ClosedSubgraph<'index> {
    names: FxHashSet<PackageName>,
    nodes: FxHashMap<PubGrubPackage, Rc<Release<'index>>>,
}

impl<'index> PinnedDependencies<'index> {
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
        // A project group can appear in several conflict sets through
        // include-group. Its assignment can't affect which extras a registry
        // dependency activates unless the conflicts involve extras directly.
        if s.conflicts.iter().flat_map(ConflictSet::iter).any(|item| {
            item.package() != name || !matches!(item.as_ref().kind(), ConflictKindRef::Group(_))
        }) {
            return None;
        }
        let pins = s
            .preferences
            .iter()
            .filter_map(|(name, prefs)| {
                if s.workspace_members.contains(name)
                    || s.urls.any_url(name)
                    || s.indexes.contains_key(name)
                {
                    return None;
                }
                let mut pin = None;
                for (_, _, v) in prefs {
                    if pin.is_some_and(|p| p != v) {
                        return None;
                    }
                    pin = Some(v);
                }
                Some((name.clone(), pin?.clone()))
            })
            .collect::<FxHashMap<_, _>>();
        if pins.is_empty() {
            return None;
        }
        Some(Box::new(Self {
            pins,
            ..Self::default()
        }))
    }

    pub(super) fn observe(&mut self, resolution: &Resolution<'_>) {
        let mut changed = false;
        // Completed forks add preferences. If one picks a different version,
        // later forks may prefer it, so stop substituting this package.
        for (p, v) in &resolution.nodes {
            if self.pins.get(&p.name).is_some_and(|pin| pin != v) {
                self.pins.remove(&p.name);
                changed = true;
            }
        }
        if changed {
            for scope in self.scopes.values_mut() {
                scope.closed = None;
            }
        }
    }

    pub(super) fn record<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        state: &ForkState<'index>,
        version: &Version,
        deps: &[PubGrubDependency],
    ) -> Option<()> {
        let p = &state.pubgrub.package_store[state.next];
        let name = p.name_no_root()?;
        if self.pins.get(name)? != version {
            return None;
        }
        if !matches!(
            super::PackageSource::from_fork(p, &state.fork_urls, &state.fork_indexes),
            super::PackageSource::Registry(None)
        ) || deps
            .iter()
            .any(|d| d.source != DependencySource::Unspecified || d.package.group().is_some())
        {
            return None;
        }
        let marker = python_region(&state.env)?;
        let scope = self.scopes.entry(marker).or_default();
        if !scope.nodes.contains_key(p) {
            // The version listing is immutable after its one registered request
            // completes. Confirm the preference and metadata once per pinned name.
            if !self.ready.contains(name) {
                ready_for_all_ranges(s, name, version)?;
                self.ready.insert(name.clone());
            }
            let file = if p.base_package().is_some() {
                None
            } else {
                Some(state.pins.registered(name, version)?)
            };
            scope.nodes.insert(
                p.clone(),
                Rc::new(Release {
                    name: name.clone(),
                    version: version.clone(),
                    dependencies: deps
                        .iter()
                        .map(|d| (d.package.clone(), d.version.clone()))
                        // Proxy-to-base dependencies are added separately in PubGrub.
                        .chain(
                            p.base_package()
                                .map(|q| (q.clone(), Range::singleton(version.clone()))),
                        )
                        .collect(),
                    file,
                }),
            );
            scope.closed = None;
        }
        Some(())
    }

    pub(super) fn reduce(
        &mut self,
        pending: &PendingFork<'index>,
        project: &PackageName,
    ) -> Option<Box<ReducedFork<'index>>> {
        let ForkAction::Dependencies { fork, version } = &pending.action else {
            return None;
        };
        let scope = self.scopes.get_mut(&python_region(&fork.env)?)?;
        let closed = scope
            .closed
            .get_or_insert_with(|| Rc::new(ClosedSubgraph::find(&self.pins, &scope.nodes)));
        if closed.names.is_empty() {
            return None;
        }
        Some(Box::new(ReducedFork {
            project: project.clone(),
            original: PendingFork {
                state: Rc::clone(&pending.state),
                action: ForkAction::Dependencies {
                    fork: fork.clone(),
                    version: version.clone(),
                },
            },
            closed: Rc::clone(closed),
            omitted: FxHashMap::default(),
        }))
    }
}

impl<'index> ClosedSubgraph<'index> {
    /// Any name with an unverified dependency must stay in PubGrub.
    /// Walk backwards until the remaining names form a closed subgraph.
    fn find(
        pins: &FxHashMap<PackageName, Version>,
        known: &FxHashMap<PubGrubPackage, Rc<Release<'index>>>,
    ) -> Self {
        let mut parents: FxHashMap<_, Vec<_>> = FxHashMap::default();
        let mut todo = Vec::new();
        for row in known.values() {
            let v = &row.version;
            let deps = &row.dependencies;
            let parent = &row.name;
            if pins.get(parent) != Some(v) {
                todo.push(parent);
            }
            for (q, r) in deps.iter() {
                if let Some(child) = known.get(q)
                    && r.contains(&child.version)
                {
                    parents.entry(&child.name).or_default().push(parent);
                } else {
                    todo.push(parent);
                }
            }
        }
        let mut excluded = FxHashSet::default();
        while let Some(p) = todo.pop() {
            if excluded.insert(p) {
                todo.extend(parents.remove(p).into_iter().flatten());
            }
        }
        let nodes = known
            .iter()
            .filter(|(_, node)| !excluded.contains(&node.name))
            .map(|(p, row)| (p.clone(), row.clone()))
            .collect::<FxHashMap<_, _>>();
        Self {
            names: nodes.values().map(|node| node.name.clone()).collect(),
            nodes,
        }
    }
}

pub(super) struct ReducedFork<'index> {
    project: PackageName,
    original: PendingFork<'index>,
    closed: Rc<ClosedSubgraph<'index>>,
    omitted: FxHashMap<(PubGrubPackage, Version), Rc<[Edge]>>,
}
impl<'index> ReducedFork<'index> {
    pub(super) fn original(self) -> PendingFork<'index> {
        self.original
    }

    pub(super) fn filter(
        &mut self,
        p: &PubGrubPackage,
        v: &Version,
        deps: &mut Vec<PubGrubDependency>,
    ) -> Option<()> {
        if p.name_no_root()
            .is_some_and(|n| self.closed.names.contains(n))
        {
            return None;
        }
        let mut ok = true;
        let mut removed = Vec::new();
        deps.retain(|d| {
            if d.source.explicit_index().is_some()
                || (d.source.verbatim_url().is_some()
                    && d.package.name_no_root() != Some(&self.project))
            {
                ok = false;
                return true;
            }
            if d.package
                .name_no_root()
                .is_some_and(|n| self.closed.names.contains(n))
            {
                if self
                    .closed
                    .nodes
                    .get(&d.package)
                    .is_none_or(|row| !d.version.contains(&row.version))
                {
                    ok = false;
                }
                removed.push((d.package.clone(), d.version.clone()));
                false
            } else {
                true
            }
        });
        if ok && !removed.is_empty() {
            self.omitted
                .insert((p.clone(), v.clone()), Rc::from(removed));
        }
        ok.then_some(())
    }

    pub(super) fn expand(
        self,
        state: &mut ForkState<'index>,
        solution: &mut FxHashMap<Id<PubGrubPackage>, Version>,
    ) -> Edges {
        let mut edges = Edges::default();
        let mut queue = Vec::new();
        for ((p, v), deps) in self.omitted {
            let id = state.pubgrub.package_store.alloc(p);
            if solution.get(&id) == Some(&v) {
                queue.push((id, deps));
            }
        }
        let mut restored = 0usize;
        while let Some((from, deps)) = queue.pop() {
            for (q, r) in deps.iter() {
                let to = state.pubgrub.package_store.alloc(q.clone());
                edges.entry(from).or_default().push((to, r.clone()));
                if let std::collections::hash_map::Entry::Vacant(place) = solution.entry(to) {
                    let row = &self.closed.nodes[q];
                    let v = &row.version;
                    let children = &row.dependencies;
                    if let Some(file) = &row.file {
                        state.pins.restore(file);
                    }
                    place.insert(v.clone());
                    restored += 1;
                    queue.push((to, children.clone()));
                }
            }
        }
        if restored > 0 {
            tracing::debug!("Reused {restored} pinned nodes from earlier forks");
        }
        edges
    }
}

fn python_region(env: &ResolverEnvironment) -> Option<MarkerTree> {
    let marker = env.fork_markers()?;
    if marker.is_true() {
        return Some(marker);
    }
    let MarkerTreeKind::Version(condition) = marker.kind() else {
        return None;
    };
    (condition.key() == CanonicalMarkerValueVersion::PythonFullVersion
        && condition
            .edges()
            .all(|(_, child)| child.is_true() || child.is_false()))
    .then_some(marker)
}

fn ready_for_all_ranges<I: InstalledPackagesProvider>(
    ctx: &ResolverState<I>,
    name: &PackageName,
    v: &Version,
) -> Option<()> {
    let listing = ctx.index.implicit().get(name)?;
    let VersionsResponse::Found(maps) = &*listing else {
        return None;
    };
    let [map] = maps.as_slice() else {
        return None;
    };
    if map.local() || map.get_metadata(v).is_some() {
        return None;
    }
    let env = ResolverEnvironment::universal(vec![]);
    let pick = ctx.selector.select(
        name,
        &Range::singleton(v.clone()),
        maps,
        &ctx.preferences,
        &ctx.installed_packages,
        &ctx.exclusions,
        None,
        &env,
        ctx.tags.as_ref(),
    )?;
    if pick.version() != v || !matches!(pick.choice_kind(), VersionChoiceKind::Preference) {
        return None;
    }
    let dist = pick.compatible()?.for_resolution();
    ctx.index.distributions().get(&dist.distribution_id())?;
    Some(())
}
