//! Some dependency groups in a conflict set share pinned dependencies. When
//! an entire subgraph can use its pins, each incoming requirement only needs
//! to be checked against the pinned version at its destination. Keep those
//! edges to restore the graph and its chosen files after a successful solve.
//!
//! If any incoming requirement, source or later partition invalidates this
//! reduction, solve the original fork to preserve selection and diagnostics.
//!
//! Group choices in the same Python region often hit the same conflict.
//! Start with all dependencies until those conflicts have been resolved. We can
//! then omit pinned names if neither they nor their dependencies have been seen.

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
    previous_conflicts: u32,
    nodes: FxHashMap<PubGrubPackage, Rc<Release<'index>>>,
    closed: Option<Rc<ClosedSubgraph<'index>>>,
}

struct ClosedSubgraph<'index> {
    /// Every name we may omit, and the names that depend on it.
    parents: FxHashMap<PackageName, Vec<PackageName>>,
    nodes: FxHashMap<PubGrubPackage, Rc<Release<'index>>>,
}

impl<'index> PinnedDependencies<'index> {
    pub(super) fn start<I: InstalledPackagesProvider>(
        resolver: &ResolverState<I>,
    ) -> Option<Box<Self>> {
        // Inspecting overrides would record exclusions that this solve may never use.
        if resolver.recorder.is_some() {
            return None;
        }
        let name = resolver.workspace_members.first()?;
        if resolver.conflicts.iter().count() < 2
            || resolver.workspace_members.len() != 1
            || resolver
                .constraints
                .requirements()
                .chain(resolver.modifiers.global_overrides())
                .chain(resolver.modifiers.scoped_overrides())
                .next()
                .is_some()
            || resolver.options.resolution_mode != ResolutionMode::Highest
            || resolver.env.marker_environment().is_some()
            || resolver.locations.indexes().nth(1).is_some()
            || resolver.locations.flat_indexes().next().is_some()
            || resolver.dependency_mode.is_direct()
            || resolver.options.torch_backend.is_some()
            || resolver.variants_target.is_some()
            || !resolver.options.artifact_environments.is_empty()
            || !resolver
                .requirements
                .iter()
                .all(|range| range.name == *name && range.marker.is_true())
        {
            return None;
        }
        // A project group can appear in several conflict sets through
        // include-group. Its assignment can't affect which extras a registry
        // dependency activates unless the conflicts involve extras directly.
        if resolver
            .conflicts
            .iter()
            .flat_map(ConflictSet::iter)
            .any(|item| {
                item.package() != name || !matches!(item.as_ref().kind(), ConflictKindRef::Group(_))
            })
        {
            return None;
        }
        let pins = resolver
            .preferences
            .iter()
            .filter_map(|(name, prefs)| {
                if resolver.workspace_members.contains(name)
                    || resolver.urls.any_url(name)
                    || resolver.indexes.contains_key(name)
                {
                    return None;
                }
                let mut pin = None;
                for (_, _, version) in prefs {
                    if pin.is_some_and(|previous| !same_version(previous, version)) {
                        return None;
                    }
                    pin = Some(version);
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

    pub(super) fn observe(&mut self, resolution: &Resolution<'_>, conflicts: u32) {
        if let Some(region) = python_region(&resolution.env)
            && let Some(scope) = self.scopes.get_mut(&region)
        {
            scope.previous_conflicts = conflicts;
        }
        let mut changed = false;
        // Completed forks add preferences. If one picks a different version,
        // later forks may prefer it, so stop substituting this package.
        for (package, version) in &resolution.nodes {
            if self
                .pins
                .get(&package.name)
                .is_some_and(|pin| !same_version(pin, version))
            {
                self.pins.remove(&package.name);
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
        resolver: &ResolverState<I>,
        state: &ForkState<'index>,
        version: &Version,
        dependencies: &[PubGrubDependency],
    ) -> Option<()> {
        let package = &state.pubgrub.package_store[state.next];
        let name = package.name_no_root()?;
        if !same_version(self.pins.get(name)?, version) {
            return None;
        }
        if !matches!(
            super::PackageSource::from_fork(package, &state.fork_urls, &state.fork_indexes),
            super::PackageSource::Registry(None)
        ) || dependencies.iter().any(|dependency| {
            dependency.source != DependencySource::Unspecified
                || dependency.package.group().is_some()
        }) {
            return None;
        }
        let marker = python_region(&state.env)?;
        let scope = self.scopes.entry(marker).or_default();
        if !scope.nodes.contains_key(package) {
            // The version listing is immutable after its one registered request
            // completes. Confirm the preference and metadata once per pinned name.
            if !self.ready.contains(name) {
                ready_for_all_ranges(resolver, name, version)?;
                self.ready.insert(name.clone());
            }
            let file = if package.base_package().is_some() {
                None
            } else {
                Some(state.pins.registered(name, version)?)
            };
            scope.nodes.insert(
                package.clone(),
                Rc::new(Release {
                    name: name.clone(),
                    version: version.clone(),
                    dependencies: dependencies
                        .iter()
                        .map(|dependency| (dependency.package.clone(), dependency.version.clone()))
                        // Proxy-to-base dependencies are added separately in PubGrub.
                        .chain(
                            package
                                .base_package()
                                .map(|child| (child.clone(), Range::singleton(version.clone()))),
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
        if closed.parents.is_empty() {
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
            expected_conflicts: scope.previous_conflicts,
            exposed: None,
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
        let mut parents: FxHashMap<PackageName, Vec<PackageName>> = FxHashMap::default();
        let mut invalid = Vec::new();
        for release in known.values() {
            parents.entry(release.name.clone()).or_default();
            if pins
                .get(&release.name)
                .is_none_or(|pin| !same_version(pin, &release.version))
            {
                invalid.push(release.name.clone());
            }
            for (dependency, range) in release.dependencies.iter() {
                if let Some(child) = known.get(dependency)
                    && range.contains(&child.version)
                {
                    parents
                        .entry(child.name.clone())
                        .or_default()
                        .push(release.name.clone());
                } else {
                    invalid.push(release.name.clone());
                }
            }
        }
        while let Some(name) = invalid.pop() {
            invalid.extend(parents.remove(&name).into_iter().flatten());
        }
        Self {
            nodes: known
                .iter()
                .filter(|(_, release)| parents.contains_key(&release.name))
                .map(|(package, release)| (package.clone(), release.clone()))
                .collect(),
            parents,
        }
    }
}

pub(super) struct ReducedFork<'index> {
    pub(super) expected_conflicts: u32,
    project: PackageName,
    original: PendingFork<'index>,
    closed: Rc<ClosedSubgraph<'index>>,
    exposed: Option<FxHashSet<PackageName>>,
    omitted: FxHashMap<(PubGrubPackage, Version), Rc<[Edge]>>,
}

impl<'index> ReducedFork<'index> {
    /// Leave every name already mentioned by the ordinary solver in PubGrub.
    /// A saved release that depends on such a name must stay visible too.
    pub(super) fn excluding_seen(
        mut self: Box<Self>,
        state: &ForkState<'index>,
    ) -> Option<Box<Self>> {
        let closed = &self.closed;
        let mut todo = state.priorities.names().collect::<Vec<_>>();
        let mut exposed = FxHashSet::default();
        while let Some(name) = todo.pop() {
            // The list can still refer to parents removed from the closed graph.
            if let Some(parents) = closed.parents.get(name)
                && exposed.insert(name.clone())
            {
                todo.extend(parents);
            }
        }
        let remaining = closed.parents.len() - exposed.len();
        if remaining == 0 {
            return None;
        }
        tracing::debug!("Considering {remaining} unseen pinned names after an ordinary conflict");
        self.exposed = Some(exposed);
        Some(self)
    }

    fn can_omit(&self, name: &PackageName) -> bool {
        self.closed.parents.contains_key(name)
            && self
                .exposed
                .as_ref()
                .is_none_or(|exposed| !exposed.contains(name))
    }

    pub(super) fn original(self) -> PendingFork<'index> {
        self.original
    }

    pub(super) fn filter(
        &mut self,
        package: &PubGrubPackage,
        version: &Version,
        dependencies: &mut Vec<PubGrubDependency>,
    ) -> Option<()> {
        if package
            .name_no_root()
            .is_some_and(|name| self.can_omit(name))
        {
            return None;
        }
        let mut valid = true;
        let mut removed = Vec::new();
        dependencies.retain(|dependency| {
            if dependency.source.explicit_index().is_some()
                || (dependency.source.verbatim_url().is_some()
                    && dependency.package.name_no_root() != Some(&self.project))
            {
                valid = false;
                return true;
            }
            if dependency
                .package
                .name_no_root()
                .is_some_and(|name| self.can_omit(name))
            {
                if self
                    .closed
                    .nodes
                    .get(&dependency.package)
                    .is_none_or(|release| !dependency.version.contains(&release.version))
                {
                    valid = false;
                }
                removed.push((dependency.package.clone(), dependency.version.clone()));
                false
            } else {
                true
            }
        });
        if valid && !removed.is_empty() {
            self.omitted
                .insert((package.clone(), version.clone()), Rc::from(removed));
        }
        valid.then_some(())
    }

    pub(super) fn expand(
        self,
        state: &mut ForkState<'index>,
        solution: &mut FxHashMap<Id<PubGrubPackage>, Version>,
    ) -> Edges {
        let mut edges = Edges::default();
        let mut queue = Vec::new();
        for ((package, version), dependencies) in self.omitted {
            let id = state.pubgrub.package_store.alloc(package);
            if solution.get(&id) == Some(&version) {
                queue.push((id, dependencies));
            }
        }
        let mut restored = 0usize;
        while let Some((from, dependencies)) = queue.pop() {
            for (child, range) in dependencies.iter() {
                let to = state.pubgrub.package_store.alloc(child.clone());
                edges.entry(from).or_default().push((to, range.clone()));
                if let std::collections::hash_map::Entry::Vacant(place) = solution.entry(to) {
                    let release = &self.closed.nodes[child];
                    let version = &release.version;
                    let children = &release.dependencies;
                    if let Some(file) = &release.file {
                        state.pins.restore(file);
                    }
                    place.insert(version.clone());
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
    resolver: &ResolverState<I>,
    name: &PackageName,
    version: &Version,
) -> Option<()> {
    // An explicit pre-release requirement can apply to just one group.
    // Leave pre-release pins to be selected in each fork.
    if version.any_prerelease() {
        return None;
    }
    let listing = resolver.index.implicit().get(name)?;
    let VersionsResponse::Found(maps) = &*listing else {
        return None;
    };
    let [map] = maps.as_slice() else {
        return None;
    };
    if map.local() || map.get_metadata(version).is_some() {
        return None;
    }
    let env = ResolverEnvironment::universal(vec![]);
    let pick = resolver.selector.select(
        name,
        &Range::singleton(version.clone()),
        maps,
        &resolver.preferences,
        &resolver.installed_packages,
        &resolver.exclusions,
        None,
        &env,
        resolver.tags.as_ref(),
    )?;
    if !same_version(pick.version(), version)
        || !matches!(pick.choice_kind(), VersionChoiceKind::Preference)
    {
        return None;
    }
    let dist = pick.compatible()?.for_resolution();
    resolver
        .index
        .distributions()
        .get(&dist.distribution_id())?;
    Some(())
}

/// A pin can determine the spelling of the version in the lockfile.
fn same_version(left: &Version, right: &Version) -> bool {
    left == right && left.release().len() == right.release().len()
}
