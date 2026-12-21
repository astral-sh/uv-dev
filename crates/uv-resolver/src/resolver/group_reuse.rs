//! Reuse solved releases across a single project's conflicting groups.
//!
//! Within a fixed marker region, changing groups changes the requirements
//! on the project. Registry releases and their effective dependencies stay
//! the same. We can sometimes follow those requirements from the roots to
//! the leaves without making a choice. See [`Region::follow`].
//!
//! Start only from the real requirements of a new root fork. Check every
//! incoming range against the current preferences. If all paths agree and
//! we've already added each dependency edge in an earlier solution, only
//! the new marker needs to be merged into the graph.
//!
//! Use the normal solver if a release, dependency or edge is missing. It
//! also handles subregions created by further splitting and all failures.
use super::{
    ForkState, FxHashMap, Id, IndexUrl, InstalledPackagesProvider, MarkerTree, MetadataResponse,
    PackageName, Preferences, PreviewFeature, PubGrubPackage, PubGrubPackageInner as Node,
    PythonRequirement, Range, ResolutionGraphBuilder, ResolutionMode, ResolverState, Version,
    VersionsResponse, debug,
};
use crate::prerelease::PrereleaseStrategy;
use indexmap::IndexSet;
use petgraph::graph::EdgeIndex;
use rustc_hash::FxBuildHasher;
use std::sync::Arc;
use uv_pypi_types::VerbatimParsedUrl;

// Never reuse solver IDs between forks. A release here is a particular
// PubGrub package (which may denote an extra or marker proxy) and version.
type ReleaseId = usize;
type PackageId = usize;
type RangeId = usize;

const ROOT: ReleaseId = usize::MAX;
// Bound retained entries per marker region and comparisons per attempt.
const LIMIT: usize = 65_536;
type SolverId = Id<PubGrubPackage>;
type Edge = (EdgeIndex, MarkerTree);
type Interned<T> = IndexSet<T, FxBuildHasher>;
type Pair = (ReleaseId, ReleaseId);
/// An ordinary dependency emits one edge. An extra adds another edge to
/// its base. Implied proxy dependencies can emit neither.
type EmittedEdges = [Option<Edge>; 2];

pub(super) struct SolvedReleases {
    project: PackageName,
    scope: Option<(MarkerTree, PythonRequirement)>,
    region: Option<Region>,
}

#[derive(Default)]
struct Region {
    retained: usize,
    project_pin: Option<(Arc<VerbatimParsedUrl>, Version)>,
    packages: Interned<PubGrubPackage>,
    ranges: Interned<Range<Version>>,
    bases: FxHashMap<PackageName, PackageId>,
    ids: FxHashMap<(PackageId, Version), ReleaseId>,
    releases: Vec<Release>,
    edges: FxHashMap<Pair, EmittedEdges>,
}

struct Release {
    package: PackageId,
    version: Version,
    index: Option<IndexUrl>,
    requires: Option<Vec<Requirement>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Requirement {
    package: PackageId,
    range: RangeId,
}

/// Collected while converting a solved fork to its usual dependency graph.
/// Pair each emitted marker with the graph edge that actually received it.
/// A later fork can then extend those edges without inserting nodes again.
#[derive(Default)]
pub(super) struct Recording {
    ids: FxHashMap<SolverId, ReleaseId>,
    pairs: FxHashMap<Pair, EmittedEdges>,
    emitted: Vec<(Pair, MarkerTree, bool)>,
    pub(super) merged: Vec<EdgeIndex>,
}
impl Recording {
    pub(super) fn edge(&mut self, p: SolverId, q: SolverId, marker: MarkerTree, base: bool) {
        self.emitted
            .push(((self.ids[&p], self.ids[&q]), marker, base));
    }
}

/// Require every observation of this key to agree. Report whether it was new.
fn require_consistent<K: Eq + std::hash::Hash, V: PartialEq>(
    map: &mut FxHashMap<K, V>,
    key: K,
    value: V,
) -> Option<bool> {
    use std::collections::hash_map::Entry;
    Some(match map.entry(key) {
        Entry::Vacant(e) => {
            e.insert(value);
            true
        }
        Entry::Occupied(e) => {
            (e.get() == &value).then_some(())?;
            false
        }
    })
}

impl SolvedReleases {
    pub(super) fn new<I: InstalledPackagesProvider>(
        resolver: &ResolverState<I>,
    ) -> Option<Box<Self>> {
        if resolver.conflicts.iter().count() < 2
            || resolver.workspace_members.len() != 1
            || !matches!(resolver.options.resolution_mode, ResolutionMode::Highest)
            || resolver.tags.is_some()
            || !resolver.options.artifact_environments.is_empty()
            || resolver.recorder.is_some()
            || resolver.variants_target.is_some()
            || resolver.dependency_mode.is_direct()
            || !resolver.indexes.is_empty()
            || resolver.locations.flat_indexes().next().is_some()
            || uv_preview::is_enabled(PreviewFeature::WheelVariants)
            || resolver.constraints.requirements().next().is_some()
            || !resolver.modifiers.is_empty()
        {
            return None;
        }
        let project = resolver.workspace_members.first()?;
        if !resolver.urls.single_member(project)
            || resolver
                .requirements
                .iter()
                .any(|req| req.name != *project || !req.marker.is_true())
        {
            return None;
        }
        for item in resolver
            .conflicts
            .iter()
            .flat_map(uv_pypi_types::ConflictSet::iter)
        {
            if item.package() != project || item.group().is_none() {
                return None;
            }
        }
        Some(Box::new(Self {
            project: project.clone(),
            scope: None,
            region: None,
        }))
    }

    /// Bound the cache to consecutive forks in the same marker region.
    pub(super) fn reuse(
        &mut self,
        state: &ForkState<'_>,
        root_version: &Version,
        prereleases: &PrereleaseStrategy,
        prefs: &Preferences,
        output: &mut ResolutionGraphBuilder<'_>,
    ) -> Option<()> {
        let scope = state.env.try_universal_markers()?;
        let key = scope.pep508();
        if self
            .scope
            .as_ref()
            .is_none_or(|(k, py)| k != &key || py != &state.python_requirement)
        {
            self.scope = Some((key, state.python_requirement.clone()));
            self.region = Some(Region::default());
        }
        let region = self.region.as_ref()?;
        let edges = region.follow(&self.project, root_version, state, prefs, prereleases)?;
        // Each selected release already has a resolver preference with
        // this exact PEP 508 marker, index and version spelling.
        // Inserting another would preserve the same ranking.
        output.extend(scope, edges.into_iter());
        debug!("Reused solved releases for {}", state.env);
        Some(())
    }

    /// Learn only from a completed solve that covers this entire region.
    pub(super) fn certify<I: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<I>,
        state: &ForkState<'_>,
    ) -> Option<Box<Recording>> {
        let (k, py) = self.scope.as_ref()?;
        if *k != state.env.try_universal_markers()?.pep508() || py != &state.python_requirement {
            return None;
        }
        let result = self.region.as_mut()?.record(&self.project, resolver, state);
        if result.is_none() {
            self.region = None;
        }
        result
    }

    pub(super) fn save(&mut self, recording: Box<Recording>) {
        if self
            .region
            .as_mut()
            .and_then(|resolver| resolver.save(*recording))
            .is_none()
        {
            self.region = None;
        }
    }
}

impl Region {
    fn charge(&mut self, n: usize) -> Option<()> {
        self.retained = self.retained.saturating_add(n);
        (self.retained <= LIMIT).then_some(())
    }

    fn record<I: InstalledPackagesProvider>(
        &mut self,
        project: &PackageName,
        resolver: &ResolverState<I>,
        state: &ForkState<'_>,
    ) -> Option<Box<Recording>> {
        if !state.fork_urls.contains_key(project) {
            return None;
        }
        let solution: FxHashMap<_, _> = state.pubgrub.partial_solution.extract_solution().collect();
        let mut recording = Box::<Recording>::default();
        let mut remaining = LIMIT.checked_sub(solution.len())?;
        for (&id, version) in &solution {
            let package = &state.pubgrub.package_store[id];
            if id == state.pubgrub.root_package {
                recording.ids.insert(id, ROOT);
                continue;
            }
            let name = package.name_no_root()?;
            if name != project && version.is_local() {
                return None;
            }
            let (package_id, new) = self.packages.insert_full(package.clone());
            self.charge(usize::from(new))?;
            let (url, index) = state.source(name, version);
            if name == project {
                let url = url?;
                let (source, pin) = self
                    .project_pin
                    .get_or_insert_with(|| (Arc::clone(url), version.clone()));
                if source != url || pin != version {
                    return None;
                }
            } else if url.is_some() || !resolver.installed_packages.get_packages(name).is_empty() {
                return None;
            }
            let key = (package_id, version.clone());
            let release_id = *self.ids.entry(key).or_insert(self.releases.len());
            if let Some(known) = self.releases.get(release_id) {
                if known.index.as_ref() != index
                    || known.version.release().len() != version.release().len()
                {
                    return None;
                }
            } else {
                self.charge(1)?;
                if let Node::Package { kind, marker, .. } = &**package {
                    if !marker.is_true() && name == project {
                        return None;
                    }
                    if marker.is_true() && (kind.is_base() || kind.group().is_some()) {
                        if name != project && kind.is_base() {
                            // With multiple indexes or local variants, different requirements
                            // could select another distribution for the same public version.
                            let listing = resolver.index.implicit().get(name)?;
                            let VersionsResponse::Found(maps) = &*listing else {
                                return None;
                            };
                            let [map] = maps.as_slice() else { return None };
                            if map.local() {
                                return None;
                            }
                        }
                        let response = state.pins.metadata(name, version)?.0.wait();
                        let MetadataResponse::Found(archive) = &*response else {
                            return None;
                        };
                        let deps = if let Some(g) = kind.group() {
                            if name != project {
                                return None;
                            }
                            archive.metadata.dependency_groups.get(g)?.as_ref()
                        } else {
                            require_consistent(&mut self.bases, name.clone(), package_id)?;
                            archive.metadata.requires_dist.as_ref()
                        };
                        remaining = remaining.checked_sub(deps.len())?;
                        if deps.iter().any(|d| {
                            d.name == *project
                                || !d.groups.is_empty()
                                || !matches!(
                                    d.source,
                                    uv_distribution_types::RequirementSource::Registry {
                                        index: None,
                                        ..
                                    }
                                )
                                || kind.group().is_some() && d.marker.without_extras() != d.marker
                        }) {
                            return None;
                        }
                    }
                }
                self.releases.push(Release {
                    package: package_id,
                    version: version.clone(),
                    index: index.cloned(),
                    requires: None,
                });
            }
            recording.ids.insert(id, release_id);
        }
        for (&id, version) in &solution {
            let parent = recording.ids[&id];
            let proxy = state.pubgrub.package_store[id].is_proxy();
            let mut dependencies = Vec::new();
            for dep in state.pubgrub.dependencies(id) {
                remaining = remaining.checked_sub(1)?;
                if dep.dependent != id || !dep.dependent_versions.contains(version) {
                    continue;
                }
                let dest = dep.dependency;
                let child = *recording.ids.get(&dest)?;
                if child == ROOT {
                    return None;
                }
                recording.pairs.insert((parent, child), [None; 2]);
                let range = dep.dependency_versions?;
                if !range.contains(&solution[&dest]) {
                    return None;
                }
                // Proxy ranges on the base reflect its parents in this fork.
                // Record the equality that holds in every solution.
                let range = if proxy {
                    if state.pubgrub.package_store[id].name_no_root()
                        != state.pubgrub.package_store[dest].name_no_root()
                        || solution[&dest] != *version
                    {
                        return None;
                    }
                    Range::singleton(version.clone())
                } else {
                    range.clone()
                };
                let (range, new) = self.ranges.insert_full(range);
                self.charge(usize::from(new))?;
                let req = Requirement {
                    package: self.releases[child].package,
                    range,
                };
                if parent != ROOT {
                    dependencies.push(req);
                }
            }
            if parent != ROOT {
                dependencies.sort_unstable();
                if proxy {
                    dependencies.dedup();
                }
                if let Some(known) = &self.releases[parent].requires {
                    if *known != dependencies {
                        return None;
                    }
                } else {
                    self.charge(dependencies.len())?;
                    self.releases[parent].requires = Some(dependencies);
                }
            }
        }

        Some(recording)
    }

    fn save(&mut self, mut recording: Recording) -> Option<()> {
        if recording.emitted.len() != recording.merged.len() {
            return None;
        }
        for ((pair, marker, base), index) in recording.emitted.into_iter().zip(recording.merged) {
            let e = recording.pairs.get_mut(&pair)?;
            if e[usize::from(base)]
                .replace((index, marker))
                .is_some_and(|old| old != (index, marker))
            {
                return None;
            }
        }
        for (pair, e) in recording.pairs {
            if require_consistent(&mut self.edges, pair, e)? {
                self.charge(1)?;
            }
        }
        Some(())
    }
}

impl Region {
    fn name(&self, p: PackageId) -> &PackageName {
        self.packages[p]
            .name_no_root()
            .expect("stored a named package")
    }
    fn id(&self, p: PackageId, v: &Version) -> Option<ReleaseId> {
        let id = *self.ids.get(&(p, v.clone()))?;
        (v.release().len() == self.releases[id].version.release().len()).then_some(id)
    }

    /// Each registry decision starts from a dependency range. Try its
    /// preferences in order, intersecting the range with facts present
    /// before any such decision. If every path picks v, then any further
    /// intersection containing v will pick v too. Checking the same range
    /// on the base of a proxy gives the same answer. Its initial bounds
    /// include those of the proxy, and we check agreement by name.
    ///
    /// There is one way to skip an earlier preference. We must have seen
    /// this exact decision without splitting, and one of the dependencies
    /// it adds must conflict before the solver can decide another package.
    /// All surviving decisions thus agree with the output. Propagating a
    /// learned clause under those decisions can only narrow the domains to
    /// ranges that still contain this solution.
    fn follow(
        &self,
        project: &PackageName,
        root_version: &Version,
        state: &ForkState<'_>,
        prefs: &Preferences,
        prereleases: &PrereleaseStrategy,
    ) -> Option<Vec<Edge>> {
        let (project_url, project_version) = self.project_pin.as_ref()?;
        if state.fork_urls.get(project) != Some(project_url) {
            return None;
        }
        let mut edges = Vec::new();
        let mut seen = vec![false; self.releases.len()];
        let mut pending = Vec::new();
        let mut project_deps = Vec::new();
        let root = state.pubgrub.root_package;
        for dep in state.pubgrub.dependencies(root) {
            if dep.dependent == root && dep.dependent_versions.contains(root_version) {
                let target = &state.pubgrub.package_store[dep.dependency];
                if target.name_no_root() != Some(project) {
                    return None;
                }
                project_deps.push((
                    ROOT,
                    Requirement {
                        package: self.packages.get_index_of(target)?,
                        range: self.ranges.get_index_of(dep.dependency_versions?)?,
                    },
                ));
            }
        }
        if project_deps.is_empty() {
            return None;
        }
        let mut mandatory = FxHashMap::<_, Vec<_>>::default();
        while let Some((parent, dep)) = project_deps.pop() {
            let name = self.name(dep.package);
            if name != project {
                // Unit propagation from the direct URL reaches these
                // packages before the first registry decision.
                mandatory.entry(dep.package).or_default().push(dep.range);
                let base = *self.bases.get(name)?;
                if self.packages[dep.package].is_proxy() {
                    mandatory.entry(base).or_default().push(dep.range);
                }
                pending.push((parent, dep));
                continue;
            }
            if !self.ranges[dep.range].contains(project_version) {
                return None;
            }
            let child = self.id(dep.package, project_version)?;
            edges.extend(self.edges.get(&(parent, child))?.iter().flatten());
            if !std::mem::replace(&mut seen[child], true) {
                project_deps.extend(
                    self.releases[child]
                        .requires
                        .as_ref()?
                        .iter()
                        .map(|&dep| (child, dep)),
                );
            }
        }
        let mut selected = FxHashMap::default();
        let mut budget = LIMIT;
        let mut first_choices = FxHashMap::default();
        while let Some((parent, dep)) = pending.pop() {
            let name = self.name(dep.package);
            let range = &self.ranges[dep.range];
            let key = (dep.package, dep.range);
            let version = if let Some(&v) = first_choices.get(&key) {
                v
            } else {
                let mut winner = None;
                for (v, source) in prefs.ranked(name, range, None, &state.env, || true)? {
                    budget = budget.checked_sub(1)?;
                    if v.any_prerelease()
                        && !prereleases
                            .selection(name, &state.env)
                            .allows_preference(source)
                    {
                        continue;
                    }
                    if self.rejected(dep.package, v, &mandatory, &mut budget)? {
                        continue;
                    }
                    winner = Some(v);
                    break;
                }
                let v = winner?;
                first_choices.insert(key, v);
                v
            };
            require_consistent(&mut selected, name, version)?;
            let child = self.id(dep.package, version)?;

            edges.extend(self.edges.get(&(parent, child))?.iter().flatten());
            if !std::mem::replace(&mut seen[child], true) {
                pending.extend(
                    self.releases[child]
                        .requires
                        .as_ref()?
                        .iter()
                        .map(|&dep| (child, dep)),
                );
            }
        }
        Some(edges)
    }

    /// A group can put a bound on an unmarked package without constraining
    /// the decision on a marked package. Even trying a rejected version
    /// there can split the lock at that version's Requires-Python.
    fn rejected(
        &self,
        package: PackageId,
        v: &Version,
        mandatory: &FxHashMap<PackageId, Vec<RangeId>>,
        budget: &mut usize,
    ) -> Option<bool> {
        if self.any_bound(mandatory, package, budget, |r| !r.contains(v))? {
            return Some(true);
        }

        let node = &self.packages[package];
        if matches!(&**node, Node::Marker { .. } | Node::Extra { .. }) {
            // Expanding this proxy adds an unforkable equality on
            // the unmarked base. Its solved release also establishes
            // that choosing this version doesn't fork.
            let base = *self.bases.get(self.name(package))?;
            return Some(
                self.id(base, v).is_some()
                    && self.any_bound(mandatory, base, budget, |r| !r.contains(v))?,
            );
        }
        if matches!(&**node, Node::Package { .. })
            && let Some(id) = self.id(package, v)
        {
            for dep in self.releases[id].requires.as_ref()? {
                *budget = budget.checked_sub(1)?;
                let target = &self.packages[dep.package];
                let child = if target.is_proxy() {
                    // Adding the dependency constrains its base to
                    // this range during unit propagation.
                    *self.bases.get(self.name(dep.package))?
                } else {
                    dep.package
                };
                if self.any_bound(mandatory, child, budget, |r| {
                    r.is_disjoint(&self.ranges[dep.range])
                })? {
                    return Some(true);
                }
            }
        }
        Some(false)
    }

    fn any_bound(
        &self,
        mandatory: &FxHashMap<PackageId, Vec<RangeId>>,
        package: PackageId,
        budget: &mut usize,
        mut test: impl FnMut(&Range<Version>) -> bool,
    ) -> Option<bool> {
        let Some(bounds) = mandatory.get(&package) else {
            return Some(false);
        };
        *budget = budget.checked_sub(bounds.len())?;
        Some(bounds.iter().any(|&id| test(&self.ranges[id])))
    }
}
