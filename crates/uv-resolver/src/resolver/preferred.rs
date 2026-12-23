//! Compile compatible registry solutions across workspace forks.
//!
//! Independently solved combinations of workspace extras often make identical
//! registry decisions. In one marker region we can keep a single graph
//! containing the solutions that agree on shared decisions and dependencies.
//! If another finished solution disagrees, try starting a new graph. Cache a
//! sparse bit set of the reachable decisions for each requirement.
//!
//! Once a new fork has decided its local packages, take the union for its
//! registry requirements. Check their ranges and the source and current
//! first choice of every reached decision. Require one index
//! without local version substitution. With these policies fixed, narrowing a
//! range while retaining its first choice preserves that choice. Check
//! the union of incoming ranges. These cover every positive term that could
//! introduce that package, as verified for the local terms at the cut.
//! Recheck when its preferences change or that coverage widens.
//!
//! Consider how uv would proceed from here. Every outgoing dependency is
//! satisfied in this closed graph. Unit propagation can't eliminate the
//! proposed versions. Each next package therefore takes its first choice and
//! adds the same dependencies in this Python and marker region. At completion
//! it must have chosen every reachable decision. Require a conflict-free
//! prefix and learn from complete solutions without rejection or splitting.
//!
//! Also preserve speculative fetches, which can populate the cache even for
//! unselected versions. The fetcher uses the original preferences. Certify
//! its possible choices over the union of incoming dependency ranges. Each
//! positive term arrives via one of those edges or from the local packages.
//! Intersecting further constraints can't widen it. Every possible prefetch
//! up to the selected release in this union must already be inert. Check any
//! new requirement against the certified range before using the graph.

use either::Either;
use pubgrub::{Id, State, Term};
use rustc_hash::FxHashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use tracing::debug;
use uv_distribution_types::{
    BuiltDist, Dist, Identifier, IndexUrl, RequirementSource, ResolvedDist, SourceDist,
};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::MarkerTree;
use uv_types::InstalledPackagesProvider;

use super::{ForkState, MetadataResponse, ResolverEnvironment, ResolverState, VersionsResponse};
use crate::ResolutionMode;
use crate::candidate_selector::CandidateDist;
use crate::dependency_provider::UvDependencyProvider;
use crate::preferences::Preferences;
use crate::prerelease::PrereleaseSelection;
use crate::pubgrub::PubGrubPackage;
use crate::python_requirement::PythonRequirement;

type Key = Id<PubGrubPackage>;
type Versions = crate::pubgrub::Range<Version>;
type IndexMap<K, V> = indexmap::IndexMap<K, V, rustc_hash::FxBuildHasher>;
type Requirements = FxHashMap<Key, Versions>;

#[derive(PartialEq, Eq)]
struct Environment {
    markers: MarkerTree,
    initial: Arc<[MarkerTree]>,
    python: PythonRequirement,
}
/// One bit for each distinct decision. Skip empty words to reduce the cost
/// of combining plans with only a few transitive dependencies.
type Plan = Box<[(usize, u64)]>;

struct Decision {
    version: Version,
    index: IndexUrl,
    covered: Versions,
    dependencies: Box<[usize]>,
    /// Revision of preferences for this name and whether this release
    /// ranked first when we last checked.
    certified: Option<(usize, bool)>,
}

#[derive(Default)]
struct Region {
    graph: IndexMap<PubGrubPackage, Decision>,
    plans: FxHashMap<usize, Plan>,
}

pub(super) struct PreferredSolutions {
    regions: Vec<(Environment, Region)>,
    recording: Option<(usize, Requirements)>,
    starts: u8,
    remaining: usize,
}
// A few independent forks rarely amortize the cost of compiling these solutions.
const MIN_FORKS: u8 = 8;
const MAX_REGIONS: usize = 32;
const MAX_RANK_CHECKS: usize = 512;
// Limit learning in a single solve. Spend one per stored decision, outgoing edge,
// plan, plan word or file checked during prefetch verification. When exhausted,
// keep using the existing plans.
const BUDGET: usize = 160_000;

#[derive(Clone, Copy, Debug)]
pub(super) enum Phase {
    Local,
    Registry,
}

fn requirements<IP: InstalledPackagesProvider>(
    resolver: &ResolverState<IP>,
    fork: &ForkState<'_>,
    next: Key,
) -> Option<Requirements> {
    let solver = &fork.pubgrub;
    let external = |k| resolver.external(solver.package_store[k].name_no_root());
    let local: FxHashMap<_, _> = solver.partial_solution.extract_solution().collect();
    if !local.contains_key(&solver.root_package) || local.keys().any(|&k| external(k)) {
        return None;
    }

    // Picking the next package refreshes priorities and pops that package.
    // Include it with the remaining positively required packages.
    let partial = &solver.partial_solution;
    let mut roots = Requirements::default();
    for k in std::iter::once(next).chain(partial.undecided_packages().map(|(&k, _)| k)) {
        if !local.contains_key(&k)
            && let Some(Term::Positive(range)) = partial.term_intersection_for_package(k)
        {
            if !external(k) {
                return None;
            }
            roots.insert(k, range.clone());
        }
    }

    // Verify that the cut covers every active dependency, including the
    // proxy-to-base constraints uv adds before deciding any proxy.
    for &k in local.keys().chain(roots.keys()) {
        for dep in solver.dependencies(k).filter(|d| d.dependent == k) {
            if let Some(v) = local.get(&k) {
                if !dep.dependent_versions.contains(v) {
                    continue;
                }
            } else if !roots[&k].subset_of(dep.dependent_versions) {
                return None;
            }
            let range = dep.dependency_versions?;
            if let Some(v) = local.get(&dep.dependency) {
                if !range.contains(v) {
                    return None;
                }
            } else if !roots.get(&dep.dependency)?.subset_of(range) {
                return None;
            }
        }
    }
    Some(roots)
}

impl PreferredSolutions {
    pub(super) fn new<IP: InstalledPackagesProvider>(
        resolver: &ResolverState<IP>,
    ) -> Option<Box<Self>> {
        resolver.can_reuse_registry_decisions().then(|| {
            Box::new(Self {
                regions: Vec::new(),
                recording: None,
                starts: 0,
                remaining: BUDGET,
            })
        })
    }
    pub(super) fn begin(&mut self) {
        self.recording = None;
        self.starts = self.starts.saturating_add(1);
    }

    /// Try at the first registry decision, with all active local requirements known.
    pub(super) fn restore<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &mut ForkState<'_>,
        prefs: &Preferences,
        next: Key,
    ) -> Option<ReusedDecisions<'_>> {
        let phase = fork.phase?;
        if !resolver.external(fork.pubgrub.package_store[next].name_no_root()) {
            if matches!(phase, Phase::Registry) {
                fork.phase = None;
            }
            return None;
        }
        if matches!(phase, Phase::Registry) {
            return None;
        }
        fork.phase = Some(Phase::Registry);
        if self.starts < MIN_FORKS {
            return None;
        }
        self.try_restore(resolver, fork, prefs, next)
    }
    #[inline(never)]
    fn try_restore<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &mut ForkState<'_>,
        prefs: &Preferences,
        next: Key,
    ) -> Option<ReusedDecisions<'_>> {
        let roots = requirements(resolver, fork, next)?;
        let (markers, initial) = fork.env.registry_domain(&resolver.workspace_members)?;
        let env = Environment {
            markers,
            initial: Arc::clone(initial),
            python: fork.python_requirement.clone(),
        };
        let r = if let Some(r) = self.regions.iter().rposition(|(e, _)| *e == env) {
            r
        } else if self.regions.len() < MAX_REGIONS {
            self.regions.push((env, Region::default()));
            self.regions.len() - 1
        } else {
            return None;
        };
        let region = &mut self.regions[r].1;
        let Some(decisions) = region.select(resolver, fork, prefs, &roots, &mut self.remaining)
        else {
            self.recording = Some((r, roots));
            return None;
        };
        let store = &mut fork.pubgrub.package_store;
        let mut keys = vec![None; region.graph.len()];
        let rows = decisions
            .into_iter()
            .map(|d| {
                let (package, row) = region.graph.get_index(d).unwrap();
                let key = store.alloc(package.clone());
                keys[d] = Some(key);
                (key, row)
            })
            .collect::<FxHashMap<_, _>>();
        debug!(
            "Reusing {} decisions from {} solved requirements",
            rows.len(),
            roots.len()
        );
        Some(ReusedDecisions { rows, keys })
    }
    #[inline(never)]
    pub(super) fn remember<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
    ) {
        if matches!(fork.phase, Some(Phase::Registry))
            && self.remaining != 0
            && let Some((r, roots)) = self.recording.take()
        {
            let _ = self.regions[r]
                .1
                .learn(resolver, fork, roots, &mut self.remaining);
        }
    }
}

impl Region {
    fn select<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
        prefs: &Preferences,
        roots: &Requirements,
        remaining: &mut usize,
    ) -> Option<Vec<usize>> {
        let mut union = vec![0u64; self.graph.len().div_ceil(64)];
        for (&key, range) in roots {
            let (var, _, row) = self.graph.get_full(&fork.pubgrub.package_store[key])?;
            if !range.contains(&row.version) || !range.subset_of(&row.covered) {
                return None;
            }
            let plan = match self.plans.entry(var) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(Self::closure(&self.graph, var, remaining)?),
            };
            for &(i, word) in plan.iter() {
                union[i] |= word;
            }
        }
        let mut choices = Vec::new();
        for (i, mut word) in union.into_iter().enumerate() {
            while word != 0 {
                let d = i * 64 + word.trailing_zeros() as usize;
                word &= word - 1;
                let (p, row) = self.graph.get_index_mut(d)?;
                let name = p.name_no_root()?;
                let current = prefs.revision(name);
                if row.certified.is_none_or(|(last, _)| last != current) {
                    let mut limit = MAX_RANK_CHECKS;
                    let first = check_choice(
                        resolver,
                        fork,
                        name,
                        &row.version,
                        Check::First(prefs, &row.covered),
                        &mut limit,
                    )
                    .is_some();
                    row.certified = Some((current, first));
                }
                if !row.certified?.1 || !registry(resolver, fork, name) {
                    return None;
                }
                choices.push(d);
            }
        }
        Some(choices)
    }

    fn learn<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
        mut incoming: Requirements,
        remaining: &mut usize,
    ) -> Option<()> {
        let solver = &fork.pubgrub;
        let solution = solver
            .partial_solution
            .extract_solution()
            .filter(|(k, _)| resolver.external(solver.package_store[*k].name_no_root()))
            .collect::<FxHashMap<_, _>>();
        let changed = solution.iter().any(|(&k, v)| {
            self.graph.get(&solver.package_store[k]).is_some_and(|old| {
                &old.version != v || old.version.release().len() != v.release().len()
            })
        });
        let mut fresh = Self::default();
        let this = if changed { &mut fresh } else { &mut *self };
        let mut next = this.graph.len();
        let slots: IndexMap<_, _> = solution
            .keys()
            .map(|&k| {
                let slot = this
                    .graph
                    .get_index_of(&solver.package_store[k])
                    .unwrap_or_else(|| {
                        let id = next;
                        next += 1;
                        id
                    });
                (k, slot)
            })
            .collect();
        if next == this.graph.len()
            && incoming
                .iter()
                .all(|(k, v)| v.subset_of(&this.graph[slots[k]].covered))
        {
            return Some(());
        }

        // Assign all new nodes a slot before visiting edges. Dependencies
        // may contain cycles.
        let mut edges = Vec::with_capacity(slots.len());
        for &key in slots.keys() {
            let v = &solution[&key];
            let mut children = Vec::new();
            for dep in solver.dependencies(key) {
                if dep.dependent == key && dep.dependent_versions.contains(v) {
                    let range = incoming
                        .entry(dep.dependency)
                        .or_insert_with(Versions::empty);
                    *range = range.union(dep.dependency_versions?);
                    children.push(*slots.get(&dep.dependency)?);
                }
            }
            children.sort_unstable();
            edges.push(children.into_boxed_slice());
        }

        // Make the extension available only when it is complete. Every
        // published vertex then has a solution for its entire closure.
        let mut extension = Vec::new();
        for ((k, slot), dependencies) in slots.into_iter().zip(edges) {
            let p = &solver.package_store[k];
            let name = p.name_no_root()?;
            if !registry(resolver, fork, name) {
                return None;
            }
            let v = &solution[&k];
            let covered = incoming.remove(&k)?;
            let input = Check::Prefetch(&covered);
            if let Some((_, row)) = this.graph.get_index_mut(slot) {
                if row.dependencies != dependencies {
                    return None;
                }
                if !covered.subset_of(&row.covered) {
                    check_choice(resolver, fork, name, v, input, remaining)?;
                    row.covered = row.covered.union(&covered);
                    row.certified = None;
                }
            } else {
                let index = verified(resolver, fork, name, v)?;
                check_choice(resolver, fork, name, v, input, remaining)?;
                *remaining = remaining.checked_sub(1 + dependencies.len())?;
                let row = Decision {
                    version: v.clone(),
                    index: index.clone(),
                    dependencies,
                    covered,
                    certified: None,
                };
                debug_assert_eq!(slot, this.graph.len() + extension.len());
                extension.push((p.clone(), row));
            }
        }
        this.graph.extend(extension);
        if changed {
            *self = fresh;
        }
        Some(())
    }

    fn closure(
        graph: &IndexMap<PubGrubPackage, Decision>,
        root: usize,
        remaining: &mut usize,
    ) -> Option<Plan> {
        let mut words = vec![0u64; graph.len().div_ceil(64)];
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let bit = 1 << (id % 64);
            let word = &mut words[id / 64];
            if *word & bit == 0 {
                *word |= bit;
                stack.extend_from_slice(&graph[id].dependencies);
            }
        }
        let plan: Plan = words
            .into_iter()
            .enumerate()
            .filter(|&(_, bits)| bits != 0)
            .collect();
        *remaining = remaining.checked_sub(1 + plan.len())?;
        Some(plan)
    }
}

#[derive(Clone, Copy)]
enum Check<'a> {
    First(&'a Preferences, &'a Versions),
    Prefetch(&'a Versions),
}

/// For one implicit index, try pins, stable releases, and prereleases in
/// selector order. Stop before doing any fresh work on behalf of the selector.
/// Used for its two different inputs. The solver wants the same first choice.
/// The fetcher can make other choices, provided they were already fetched.
fn check_choice<IP: InstalledPackagesProvider>(
    resolver: &ResolverState<IP>,
    fork: &ForkState<'_>,
    name: &PackageName,
    version: &Version,
    check: Check<'_>,
    remaining: &mut usize,
) -> Option<()> {
    if version.is_local() {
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

    let universal;
    let (prefs, range, env, first) = match check {
        Check::First(prefs, range) => (prefs, range, &fork.env, true),
        Check::Prefetch(range) => {
            universal = ResolverEnvironment::universal(Vec::new());
            (&resolver.preferences, range, &universal, false)
        }
    };
    let policy = resolver.selector.prerelease_strategy().selection(name, env);
    let prefer = prefs
        .ranked(name, range, None, env, || true)
        .into_iter()
        .flatten()
        .filter(|(v, s)| !v.any_prerelease() || policy.allows_preference(*s))
        .filter_map(|(v, _)| {
            releases
                .iter(&Versions::singleton(v.clone()))
                .next()
                .map(|(_, file)| (v, file))
        });
    let highest = || {
        releases
            .iter_included(range)
            .rev()
            .filter(|(v, _)| range.contains(v))
    };
    let normal = highest()
        .filter(|(v, _)| matches!(policy, PrereleaseSelection::Allow) || !v.any_prerelease());
    let fallback = matches!(policy, PrereleaseSelection::PreferStable)
        .then(highest)
        .into_iter()
        .flatten()
        .filter(|(v, _)| v.any_prerelease());

    for ((candidate, file), pinned) in prefer
        .map(|it| (it, true))
        .chain(normal.chain(fallback).map(|it| (it, false)))
    {
        *remaining = remaining.checked_sub(1)?;
        let Some(files) = file.cached_for_prefetch().ok()? else {
            continue;
        };
        let status = CandidateDist::from(files);
        let CandidateDist::Compatible(dist) = status else {
            if first && (pinned || !status.excluded_by_timestamp()) {
                return None;
            }
            continue;
        };
        if !first
            && dist
                .requires_python()
                .is_none_or(|req| fork.python_requirement.target().is_contained_by(req))
            && resolver
                .index
                .distributions()
                .get_registered(dist.for_resolution().distribution_id())
                .is_none()
        {
            return None;
        }
        if candidate == version && candidate.release().len() == version.release().len() {
            return Some(());
        }
        if first {
            return None;
        }
    }
    None
}

pub(super) struct ReusedDecisions<'a> {
    rows: FxHashMap<Key, &'a Decision>,
    keys: Vec<Option<Key>>,
}

impl ReusedDecisions<'_> {
    pub(super) fn index(&self, key: Key) -> Option<&IndexUrl> {
        Some(&self.rows.get(&key)?.index)
    }
    pub(super) fn choices(this: Option<&Self>) -> impl Iterator<Item = (Key, Version)> + '_ {
        this.into_iter()
            .flat_map(|x| x.rows.iter())
            .map(|(&k, row)| (k, row.version.clone()))
    }
    pub(super) fn dependencies<'a>(
        this: Option<&'a Self>,
        solver: &'a State<UvDependencyProvider>,
        solution: &'a FxHashMap<Key, Version>,
        package: Key,
        version: &'a Version,
    ) -> impl Iterator<Item = (Key, &'a Version)> {
        match this.and_then(|r| Some((&r.keys, r.rows.get(&package)?))) {
            None => Either::Left(active_dependencies(solver, solution, package, version)),
            Some((keys, row)) => Either::Right(row.dependencies.iter().map(move |&id| {
                let child = keys[id].expect("Every dependency is active in the plan");
                (child, &solution[&child])
            })),
        }
    }
}

impl<IP: InstalledPackagesProvider> ResolverState<IP> {
    fn external(&self, name: Option<&PackageName>) -> bool {
        name.is_some_and(|name| !self.workspace_members.contains(name))
    }

    fn can_reuse_registry_decisions(&self) -> bool {
        self.recorder.is_none()
            && !self.conflicts.is_empty()
            && self
                .conflicts
                .iter()
                .flat_map(uv_pypi_types::ConflictSet::iter)
                .all(|x| !self.external(Some(x.package())))
            && self.env.marker_environment().is_none()
            && self.constraints.requirements().next().is_none()
            && self.modifiers.scoped_overrides().next().is_none()
            && self.modifiers.global_overrides().next().is_none()
            && self.dependency_mode.is_transitive()
            && self.options.resolution_mode == ResolutionMode::Highest
            && self.installed_packages.iter().next().is_none()
            && self.locations.flat_indexes().next().is_none()
            && !uv_preview::is_enabled(uv_preview::PreviewFeature::WheelVariants)
            && self.selector.prerelease_strategy().fork_independent()
            && self.options.artifact_environments.is_empty()
            && self.options.torch_backend.is_none()
            && self.variants_target.is_none()
    }
}

fn registry<IP: InstalledPackagesProvider>(
    resolver: &ResolverState<IP>,
    fork: &ForkState<'_>,
    name: &PackageName,
) -> bool {
    // A failed lookup on another index can mask a successful one. Check
    // at learn and restore time for every name whose decisions we'll skip.
    // These names can only use the implicit registry, and we already waited
    // for their responses when choosing the versions we're reusing.
    !resolver.incomplete_packages.pin().contains_key(name)
        && !resolver.unavailable_packages.pin().contains_key(name)
        && fork.fork_indexes.get(name).is_none()
        && fork.fork_urls.get(name).is_none()
        && !resolver.indexes.contains_key(name)
        && !resolver.urls.any_url(name)
}

fn active_dependencies<'a>(
    solver: &'a State<UvDependencyProvider>,
    solution: &'a FxHashMap<Key, Version>,
    package: Key,
    version: &'a Version,
) -> impl Iterator<Item = (Key, &'a Version)> {
    solver.dependencies(package).filter_map(move |dep| {
        if dep.dependent != package || !dep.dependent_versions.contains(version) {
            return None;
        }
        let required_version = solution.get(&dep.dependency)?;
        dep.dependency_versions?
            .contains(required_version)
            .then_some((dep.dependency, required_version))
    })
}

fn verified<'a, IP: InstalledPackagesProvider>(
    resolver: &ResolverState<IP>,
    fork: &'a ForkState<'_>,
    name: &PackageName,
    version: &Version,
) -> Option<&'a IndexUrl> {
    let selected = fork.pins.get(name, version)?;
    let origin = selected.index()?;

    let ResolvedDist::Installable { dist, .. } = selected else {
        return None;
    };
    if !matches!(
        **dist,
        Dist::Built(BuiltDist::Registry(_)) | Dist::Source(SourceDist::Registry(_))
    ) || fork.pins.variants_json(name, version).is_some()
    {
        return None;
    }
    let response = fork.pins.metadata(name, version)?.0.wait();
    let MetadataResponse::Found(archive) = &*response else {
        return None;
    };
    let metadata = &archive.metadata;
    if metadata
        .requires_dist
        .iter()
        .chain(
            metadata
                .dependency_groups
                .values()
                .flat_map(|solver| solver.iter()),
        )
        .any(|row| {
            resolver.workspace_members.contains(&row.name)
                || !matches!(row.source, RequirementSource::Registry { .. })
        })
    {
        return None;
    }
    Some(origin)
}
