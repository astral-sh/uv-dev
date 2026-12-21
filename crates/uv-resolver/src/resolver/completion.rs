//! Finish a branch when every remaining package has a single predictable choice.
//!
//! Locking mutually exclusive workspace extras repeats many of the same
//! registry decisions. Remember each decision with its immediate dependencies.
//! A later branch can combine decisions from different branches, so it doesn't
//! need a previous solution for exactly the same set of extras.
//!
//! Start with the live positive terms after propagation. Check the first
//! preference in each package's live range (unrestricted for packages
//! that haven't been required yet). Require every subsequent dependency
//! to admit that choice. Intersecting with any more bounds that retain the
//! choice leaves it first. This also covers terms that a learned clause can
//! derive before the first dependency on the package has been processed.
//!
//! Check the proposed solution against every active dependency in PubGrub,
//! including dependencies attached before a backjump. Don't fill in decisions
//! with prior availability exclusions. This satisfies the original clauses,
//! so propagation through learned clauses can't invalidate any choice.
//!
//! Reuse registry metadata only in the same Python and marker region. Refuse
//! edges to workspace members, whose extras and groups can vary between
//! branches. Account for speculative requests too. If a prefetch could still
//! request uncached distribution data, let the resolver make that decision.
//!
//! A failed check leaves the trail alone. Try again if ordinary solving
//! reaches the package we couldn't verify.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{VecDeque, hash_map::Entry};

use uv_distribution_types::RequirementSource;
use uv_pypi_types::ConflictSet;

use super::{
    CandidateDist, DependencySource, ForkState, FxHashMap, Id, Identifier,
    InstalledPackagesProvider, MarkerTree, MetadataResponse, PackageName, PackageNodeKind,
    Preferences, PreviewFeature, PubGrubDependency, PubGrubPackage, PubGrubPackageInner,
    PythonRequirement, Range, ResolutionMode, ResolverEnvironment, ResolverState, Term, Version,
    VersionsResponse,
};
use crate::pins::SavedRegistryPin;
use crate::prerelease::PrereleaseSelection;

// Limit the total number of cached edges and file listings. Each attempt
// to reuse them has a separate work limit.
const CACHE_LIMIT: usize = 300_000;
const CHECK_LIMIT: u16 = 2048;

type PackageId = Id<PubGrubPackage>;
type Dependencies = Box<[(PubGrubPackage, Range<Version>)]>;
pub(super) struct Completion {
    pub(super) solution: FxHashMap<PackageId, Version>,
    pub(super) edges: FxHashMap<PackageId, Vec<PackageId>>,
}

pub(super) struct RegistryDecisions<'index> {
    remaining: usize,
    regions: FxHashMap<MarkerTree, Region<'index>>,
}

struct Region<'index> {
    python: PythonRequirement,
    packages: FxHashMap<PackageName, FxHashMap<Version, CachedVersion<'index>>>,
}

#[derive(Default)]
struct CachedVersion<'index> {
    // Extra, marker and base packages share the same file selection.
    file: OnceCell<Option<FileSelection<'index>>>,
    dependencies: FxHashMap<PubGrubPackage, Dependencies>,
}

struct FileSelection<'index> {
    version: Version,
    pin: SavedRegistryPin<'index>,
    may_prefetch: Vec<Version>,
}

struct Checked<'a, 'index> {
    file: &'a FileSelection<'index>,
    dependencies: &'a Dependencies,
}

/// Pause checks until normal solving reaches the failed requirement.
pub(super) struct NextCheck {
    waiting_for: Option<PubGrubPackage>,
    remaining: u16,
}
impl NextCheck {
    pub(super) fn new() -> Self {
        Self {
            waiting_for: None,
            remaining: CHECK_LIMIT,
        }
    }
    pub(super) fn visit(&mut self, package: &PubGrubPackage) {
        if self.waiting_for.as_ref() == Some(package) {
            self.waiting_for = None;
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.waiting_for.is_none() && self.remaining > 0
    }
}

impl<'index> RegistryDecisions<'index> {
    pub(super) fn new<I: InstalledPackagesProvider>(
        resolver: &ResolverState<I>,
    ) -> Option<Box<Self>> {
        let workspace = resolver
            .conflicts
            .iter()
            .flat_map(ConflictSet::iter)
            .all(|item| resolver.workspace_members.contains(item.package()));
        if resolver.conflicts.is_empty()
            || !workspace
            || !matches!(resolver.options.resolution_mode, ResolutionMode::Highest)
            || !resolver.options.artifact_environments.is_empty()
            || resolver.tags.is_some()
            || resolver.recorder.is_some()
            || resolver.variants_target.is_some()
            || resolver.dependency_mode.is_direct()
            || resolver.locations.flat_indexes().next().is_some()
            || resolver.modifiers.global_overrides().next().is_some()
            || resolver.modifiers.scoped_overrides().next().is_some()
            || resolver.constraints.requirements().next().is_some()
            || uv_preview::is_enabled(PreviewFeature::WheelVariants)
        {
            return None;
        }
        Some(Box::new(Self {
            remaining: CACHE_LIMIT,
            regions: FxHashMap::default(),
        }))
    }

    /// Called after uv has processed the package without splitting.
    #[inline(never)]
    pub(super) fn record<I: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<I>,
        state: &ForkState<'index>,
        package: &PubGrubPackage,
        version: &Version,
        dependencies: &[PubGrubDependency],
    ) -> Option<()> {
        let name = package.name_no_root()?;
        if self.remaining == 0 || resolver.workspace_members.contains(name) {
            return None;
        }
        let region = self
            .regions
            .entry(state.env.fork_markers()?)
            .or_insert_with(|| Region {
                python: state.python_requirement.clone(),
                packages: FxHashMap::default(),
            });
        if region.python != state.python_requirement {
            return None;
        }
        let cached = region
            .packages
            .entry(name.clone())
            .or_default()
            .entry(version.clone())
            .or_default();
        let Entry::Vacant(entry) = cached.dependencies.entry(package.clone()) else {
            return None;
        };
        self.remaining = self.remaining.saturating_sub(1 + dependencies.len());

        let implicit = |d: &PubGrubDependency| {
            d.source == DependencySource::Unspecified
                && d.package
                    .name_no_root()
                    .is_some_and(|n| !resolver.indexes.contains_key(n) && !resolver.urls.any_url(n))
        };
        if self.remaining == 0 || !dependencies.iter().all(implicit) {
            return None;
        }
        entry.insert(
            dependencies
                .iter()
                .map(|d| (d.package.clone(), d.version.clone()))
                .collect(),
        );
        if !package.is_proxy() {
            cached.file.get_or_init(|| {
                FileSelection::check(resolver, state, name, version, &mut self.remaining)
            });
        }
        Some(())
    }

    #[inline(never)]
    pub(super) fn complete(
        &self,
        state: &mut ForkState<'index>,
        preferences: &Preferences,
        next: PackageId,
        check: &mut NextCheck,
    ) -> Option<Completion> {
        let region = self.regions.get(&state.env.fork_markers()?)?;
        if region.python != state.python_requirement {
            return None;
        }
        let store = &state.pubgrub.package_store;
        region.packages.get(store[next].name_no_root()?)?;

        // Validate live positive terms before allocating IDs for new
        // dependencies. Work on a copy so that a failed check doesn't
        // affect which package ID stock assigns next.
        let mut packages = Cow::Borrowed(store);
        let trail = &state.pubgrub.partial_solution;
        let mut pending = trail.undecided_packages().map(|(&id, _)| id).chain([next]);
        let mut edges = VecDeque::<(PubGrubPackage, Option<&Range<Version>>)>::new();
        let full = Range::full();
        let decisions = OnceCell::new();
        let mut checked = FxHashMap::<PackageId, Checked>::default();

        loop {
            let (id, incoming) = if let Some(id) = pending.next() {
                (id, None)
            } else if let Some((package, bound)) = edges.pop_front() {
                (packages.to_mut().alloc(package), bound)
            } else {
                break;
            };
            check.remaining = check.remaining.checked_sub(1)?;
            let package = &packages[id];
            check.waiting_for = Some(package.clone());
            let satisfies = |version: &Version| incoming.is_none_or(|r| r.contains(version));

            if state.added_dependencies.contains_key(&id) {
                let pins =
                    decisions.get_or_init(|| trail.extract_solution().collect::<FxHashMap<_, _>>());
                if let Some(version) = pins.get(&id) {
                    satisfies(version).then_some(())?;
                    continue;
                }
            }

            let empty = match checked.entry(id) {
                Entry::Occupied(done) => {
                    satisfies(&done.get().file.version).then_some(())?;
                    continue;
                }
                Entry::Vacant(slot) => slot,
            };

            let range = match trail.term_intersection_for_package(id) {
                Some(Term::Positive(range)) => range,
                Some(Term::Negative(_)) => return None,
                None => &full,
            };
            let choice = region.first(package, range, preferences, &state.env)?;
            satisfies(&choice.file.version).then_some(())?;
            let name = package.name_no_root()?;
            if state
                .availability_exclusions
                .0
                .as_ref()
                .is_some_and(|ids| ids.contains(&id))
                || state
                    .added_dependencies
                    .get(&id)
                    .is_some_and(|set| set.contains(&choice.file.version))
                || state.prefetcher.should_prefetch(package).1
                || state.fork_urls.get(name).is_some()
                || state.fork_indexes.get(name).is_some()
            {
                return None;
            }

            // PubGrub may require the base before deciding the proxy,
            // via an implication attached on an earlier visit.
            if let Some(base) = package.base_package() {
                edges.push_back((base, None));
            }
            edges.extend(
                choice
                    .dependencies
                    .iter()
                    .map(|(p, r)| (p.clone(), Some(r))),
            );
            empty.insert(choice);
        }
        drop(pending);

        let mut solution = decisions
            .into_inner()
            .unwrap_or_else(|| trail.extract_solution().collect());
        let mut edges = FxHashMap::default();
        for (&id, choice) in &checked {
            solution.insert(id, choice.file.version.clone());
            let children = choice
                .dependencies
                .iter()
                .map(|(p, _)| packages.to_mut().alloc(p.clone()))
                .collect::<Vec<_>>();
            edges.insert(id, children);
        }
        let mut unique: FxHashMap<&PackageName, &Version> = FxHashMap::default();
        for (&id, version) in &solution {
            // The order we visit these nodes must leave the same
            // preference (including release precision) for every name.
            if let PubGrubPackageInner::Package {
                name,
                marker: MarkerTree::TRUE,
                ..
            } = &*packages[id]
            {
                let prior = unique.entry(name).or_insert(version);
                if *prior != version || prior.release().len() != version.release().len() {
                    return None;
                }
            }
            for edge in state.pubgrub.dependencies(id) {
                if edge.dependent != id || !edge.dependent_versions.contains(version) {
                    continue;
                }
                let child = edge.dependency;
                if !edge.dependency_versions?.contains(solution.get(&child)?)
                    || edges.get(&id).is_some_and(|list| !list.contains(&child))
                {
                    return None;
                }
            }
        }
        // Commit only once every choice and edge has been checked.
        for (id, choice) in checked {
            let name = packages[id]
                .name_no_root()
                .expect("verified registry package");
            state
                .pins
                .restore(name, &choice.file.version, &choice.file.pin);
        }
        if let Cow::Owned(packages) = packages {
            state.pubgrub.package_store = packages;
        }
        Some(Completion { solution, edges })
    }
}

impl<'index> Region<'index> {
    fn first(
        &self,
        package: &PubGrubPackage,
        range: &Range<Version>,
        preferences: &Preferences,
        env: &ResolverEnvironment,
    ) -> Option<Checked<'_, 'index>> {
        let name = package.name_no_root()?;
        let (version, _) = preferences
            .ranked(name, range, None, env, || true)?
            .next()?;
        let choice = self.packages.get(name)?.get(version)?;
        let file = choice.file.get()?.as_ref()?;
        if file.version.release().len() != version.release().len() {
            return None;
        }

        if matches!(
            &**package,
            PubGrubPackageInner::Package {
                kind: PackageNodeKind::Base,
                marker: MarkerTree::TRUE,
                ..
            }
        ) && file.may_prefetch.iter().any(|v| range.contains(v))
        {
            return None;
        }
        Some(Checked {
            file,
            dependencies: choice.dependencies.get(package)?,
        })
    }
}

impl<'index> FileSelection<'index> {
    fn check<I: InstalledPackagesProvider>(
        resolver: &ResolverState<I>,
        state: &ForkState<'index>,
        name: &PackageName,
        version: &Version,
        remaining: &mut usize,
    ) -> Option<Self> {
        if version.any_prerelease()
            || resolver.indexes.contains_key(name)
            || resolver.urls.any_url(name)
            || !resolver.installed_packages.get_packages(name).is_empty()
        {
            return None;
        }
        let response = state.pins.metadata(name, version)?.0.wait();
        let MetadataResponse::Found(archive) = &*response else {
            return None;
        };
        let fork_dependent = archive.metadata.requires_dist.iter().any(|d| {
            resolver.workspace_members.contains(&d.name)
                || !matches!(d.source, RequirementSource::Registry { index: None, .. })
        });
        if fork_dependent {
            return None;
        }
        let versions = resolver.index.implicit().get(name)?;
        let VersionsResponse::Found(maps) = &*versions else {
            return None;
        };
        let [releases] = maps.as_slice() else {
            return None;
        };
        if releases.local() {
            return None;
        }

        // Pre-visit uses the original preferences and a universal
        // environment, even after the current preferences admit newer
        // pins from completed forks.
        let env = ResolverEnvironment::universal(vec![]);
        let full = Range::full();
        let prefer = resolver
            .preferences
            .ranked(name, &full, None, &env, || true)
            .into_iter()
            .flatten()
            .filter_map(|(pin, _)| releases.iter(&Range::singleton(pin.clone())).next());
        let policy = resolver
            .selector
            .prerelease_strategy()
            .selection(name, &env);
        let latest = releases
            .iter_included(&full)
            .rev()
            .filter(|(v, _)| matches!(policy, PrereleaseSelection::Allow) || !v.any_prerelease());
        let mut may_prefetch = Vec::new();
        for (candidate, file) in prefer.chain(latest) {
            *remaining = remaining.checked_sub(1)?;
            match file.cached_for_prefetch() {
                Err(()) => may_prefetch.push(candidate.clone()),
                Ok(Some(files)) => {
                    if let CandidateDist::Compatible(dist) = CandidateDist::from(files) {
                        let needs_metadata = dist.requires_python().is_none_or(|req| {
                            state.python_requirement.target().is_contained_by(req)
                        });
                        if needs_metadata
                            && resolver
                                .index
                                .distributions()
                                .get_registered(dist.for_resolution().distribution_id())
                                .is_none()
                        {
                            may_prefetch.push(candidate.clone());
                        } else if candidate == version {
                            return Some(Self {
                                version: version.clone(),
                                may_prefetch,
                                pin: state.pins.save(name, version)?,
                            });
                        }
                    }
                }
                Ok(None) => {}
            }
            if candidate == version {
                return None;
            }
        }
        None
    }
}

/// Exclusions from searches in this fork, inherited by its children.
#[derive(Clone, Default)]
pub(super) struct AvailabilityFacts(Option<Box<super::FxHashSet<PackageId>>>);

impl AvailabilityFacts {
    pub(super) fn record(&mut self, id: PackageId, enabled: bool) {
        if enabled {
            self.0.get_or_insert_default().insert(id);
        }
    }
}
