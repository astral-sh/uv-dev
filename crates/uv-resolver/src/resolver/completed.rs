//! Reuse registry searches across mutually exclusive workspace requirements.
//!
//! Two extras can require the same registry packages even when they select
//! different local packages. Solve the workspace normally in each fork. This
//! preserves local source checks and tells us what each extra requires.
//!
//! [`RegistryState`] describes the input at the first registry decision. Every
//! active local dependency has been propagated by then. Accept a registry
//! solution only if it retains those local decisions in every branch, so their
//! consequences hold throughout the search. The key includes registry terms,
//! clauses, priorities and the region of the marker space still to be solved.
//!
//! A backtrack must retain a registry decision. The most recent satisfier gets
//! older at each step of conflict analysis. If the final jump target is in the
//! registry part of the trail, every resolved cause is in that part too.
//! Require registry variables in each reason. Term iteration order does not
//! change which assignment satisfied the incompatibility last. Allow at most
//! one new culprit to be scheduled per reason, to keep the same order.
//!
//! Each [`RegistryTree`] has one input and as many outputs as there were
//! completed marker regions. Check sources and preferences for every leaf,
//! including the releases it rejected. Emit leaves in ordinary search order
//! to preserve fork preferences and the first use of each artifact.
use std::collections::{BTreeSet, VecDeque};
use std::mem::Discriminant;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use either::Either;
use pubgrub::{Id, State, Term};
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::debug;

use uv_distribution_types::{
    BuiltDist, Dist, IndexUrl, RequirementSource, ResolvedDist, SourceDist,
};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::MarkerTree;
use uv_types::InstalledPackagesProvider;

use super::{ForkState, MetadataResponse, ResolverState};
use crate::dependency_provider::UvDependencyProvider;
use crate::preferences::Preferences;
use crate::pubgrub::{PubGrubPackage, PubGrubPriority};
use crate::python_requirement::PythonRequirement;

type Key = Id<PubGrubPackage>;
type Versions = crate::pubgrub::Range<Version>;

/// Wait until we have seen at least this many workspace regions.
const MIN_FORKS: u8 = 8;
/// Bound memory and the number of comparisons when every region is different.
const MAX_TREES: usize = 32;

#[derive(Default, Debug, Clone)]
pub(super) struct RegistryPhase(Option<Rc<RegistryTrail>>);

type PackageOrder = indexmap::IndexSet<Key, rustc_hash::FxBuildHasher>;

#[derive(Debug, Clone)]
struct RegistryTrail {
    in_registry: bool,
    order: PackageOrder,
}

impl RegistryPhase {
    pub(super) fn start(&mut self, root: Key) {
        self.0 = Some(Rc::new(RegistryTrail {
            in_registry: false,
            order: std::iter::once(root).collect(),
        }));
    }

    pub(super) fn disable(&mut self) {
        self.0 = None;
    }

    pub(super) fn visit(&mut self, package: &PubGrubPackage, workspace: &BTreeSet<PackageName>) {
        let Some(trail) = &mut self.0 else { return };
        let external = package
            .name_no_root()
            .is_some_and(|name| !workspace.contains(name));
        if external != trail.in_registry {
            if external {
                Rc::make_mut(trail).in_registry = true;
            } else {
                self.disable();
            }
        }
    }

    pub(super) fn proxy(&mut self, proxy: Key, base: Key) {
        if let Some(trail) = &mut self.0 {
            Rc::make_mut(trail).order.extend([proxy, base]);
        }
    }

    pub(super) fn intern(
        &mut self,
        solver: &mut State<UvDependencyProvider>,
        deps: &[crate::pubgrub::PubGrubDependency],
    ) {
        if let Some(trail) = &mut self.0 {
            // Adding the dependency records interns these same packages
            // unconditionally and in this order, before checking any of them.
            Rc::make_mut(trail).order.extend(
                deps.iter()
                    .map(|dep| solver.package_store.alloc(dep.package.clone())),
            );
        }
    }

    pub(super) fn conflict(&mut self) {
        if self.started() == Some(false) {
            self.disable();
        }
    }

    pub(super) fn check_reason(
        &mut self,
        solver: &State<UvDependencyProvider>,
        workspace: &BTreeSet<PackageName>,
        affected: Key,
        reason: &super::ConflictId<UvDependencyProvider>,
    ) {
        if self.0.is_some() {
            let external = |key: Key| {
                solver.package_store[key]
                    .name_no_root()
                    .is_some_and(|p| !workspace.contains(p))
            };
            if !external(affected) || solver.conflict_packages(reason).any(|p| !external(p)) {
                self.disable();
            }
        }
    }

    /// Propagation cannot add decisions. A registry decision still on the
    /// trail after a backjump was made strictly after this cut.
    pub(super) fn backjump(
        &mut self,
        solver: &State<UvDependencyProvider>,
        workspace: &BTreeSet<PackageName>,
    ) {
        if self.0.is_some()
            && !solver.partial_solution.extract_solution().any(|(p, _)| {
                solver.package_store[p]
                    .name_no_root()
                    .is_some_and(|name| !workspace.contains(name))
            })
        {
            self.disable();
        }
    }

    fn started(&self) -> Option<bool> {
        self.0.as_ref().map(|trail| trail.in_registry)
    }
}

fn variables<'a>(fork: &'a ForkState<'_>) -> Option<impl Iterator<Item = Key> + 'a> {
    Some(fork.phase.0.as_ref()?.order.iter().copied())
}

#[derive(PartialEq, Eq)]
struct RegistryState {
    markers: MarkerTree,
    initial: Arc<[MarkerTree]>,
    python: PythonRequirement,
    next: PubGrubPackage,
    constraints: Vec<PackageConstraints>,
    priorities: Vec<(PubGrubPackage, Discriminant<PubGrubPriority>)>,
    queue: Vec<(PubGrubPackage, Discriminant<PubGrubPriority>)>,
}

#[derive(PartialEq, Eq)]
struct PackageConstraints {
    package: PubGrubPackage,
    term: Option<Term<Versions>>,
    root_term: Option<Term<Versions>>,
    previsited: Option<Versions>,
    clauses: Vec<(PubGrubPackage, PubGrubPackage, Versions, Option<Versions>)>,
}

impl RegistryState {
    fn read<IP: InstalledPackagesProvider>(
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
        next: Key,
    ) -> Option<Self> {
        let (markers, initial) = fork.env.registry_domain(&resolver.workspace_members)?;
        let solver = &fork.pubgrub;
        let store = &solver.package_store;
        let trail = &solver.partial_solution;
        let external = |k: Key| resolver.external(store[k].name_no_root());
        let decided = trail.extract_solution().collect::<FxHashMap<_, _>>();
        if !decided.contains_key(&solver.root_package) {
            return None;
        }
        if decided
            .keys()
            .chain(fork.added_dependencies.keys())
            .chain(fork.selected_versions.keys())
            .any(|&k| external(k))
            || fork.pins.names().any(|name| resolver.external(Some(name)))
        {
            return None;
        }
        let ids = variables(fork)?;
        let mut constraints = Vec::new();
        for id in ids {
            if external(id) {
                let mut clauses = Vec::new();
                for dep in solver.dependencies(id) {
                    if external(dep.dependent) {
                        if !external(dep.dependency) {
                            return None;
                        }
                        clauses.push((
                            store[dep.dependent].clone(),
                            store[dep.dependency].clone(),
                            dep.dependent_versions.clone(),
                            dep.dependency_versions.cloned(),
                        ));
                    }
                }
                constraints.push(PackageConstraints {
                    package: store[id].clone(),
                    root_term: trail.unchanging_term_for_package(id).cloned(),
                    previsited: fork.pre_visited.get(&id).cloned(),
                    term: trail.term_intersection_for_package(id).cloned(),
                    clauses,
                });
            } else {
                // All refinements after this cut retain the decision and its consequences.
                let version = decided.get(&id)?;
                for dep in solver.dependencies(id).filter(|d| d.dependent == id) {
                    if !dep.dependent_versions.contains(version) {
                        continue;
                    }
                    let Some(Term::Positive(derived)) =
                        trail.term_intersection_for_package(dep.dependency)
                    else {
                        return None;
                    };
                    if !derived.subset_of(dep.dependency_versions?) {
                        return None;
                    }
                }
            }
        }

        let mut pending = trail.undecided_packages().collect::<Vec<_>>();
        if pending.iter().any(|(id, _)| !external(**id)) {
            return None;
        }
        pending.sort_unstable_by(|(_, a), (_, b)| b.cmp(a));
        Some(Self {
            markers,
            initial: initial.clone(),
            python: fork.python_requirement.clone(),
            next: store[next].clone(),
            constraints,
            priorities: fork
                .priorities
                .relative_order(|name| resolver.external(Some(name))),
            queue: pending
                .into_iter()
                // The queue may still have a package's older priority class.
                // Its name's rank and its own tiebreaker cannot change on
                // a trail without conflicts (see `relative_order`).
                .map(|(&id, (key, _))| (store[id].clone(), std::mem::discriminant(&key.0)))
                .collect(),
        })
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
            && self.selector.resolution_strategy().fork_independent()
            && self.selector.prerelease_strategy().fork_independent()
            && self.options.artifact_environments.is_empty()
            && self.options.torch_backend.is_none()
            && self.variants_target.is_none()
    }
}

struct RegistryLeaf {
    domain: MarkerTree,
    packages: Vec<PubGrubPackage>,
    choices: Vec<(usize, Version)>,
    index: IndexUrl,
    targets: Vec<usize>,
    adjacency: Vec<Range<usize>>,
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

impl RegistryLeaf {
    fn learn<IP: InstalledPackagesProvider>(
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
        reads: &mut FxHashMap<PackageName, usize>,
        prefs: &Preferences,
    ) -> Option<Self> {
        let solver = &fork.pubgrub;
        let table = &solver.package_store;
        if fork.phase.started() != Some(true) {
            return None;
        }
        let solution = solver
            .partial_solution
            .extract_solution()
            .collect::<FxHashMap<_, _>>();
        let ids = variables(fork)?
            .filter(|&package| resolver.external(table[package].name_no_root()))
            .collect::<Vec<_>>();
        let packages: Vec<_> = ids.iter().map(|&package| table[package].clone()).collect();
        let positions = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect::<FxHashMap<_, _>>();
        let mut targets = Vec::new();
        let mut adjacency = Vec::new();
        let mut index = None;
        let mut verified = FxHashSet::default();

        let mut names = FxHashSet::default();
        for &id in &ids {
            let name = table[id].name_no_root()?;
            if names.insert(name) {
                if !registry(resolver, fork, name) {
                    return None;
                }
                // Record before writing this leaf's preferences. Since the only
                // write is insertion, checking this count before reuse also
                // ensures every registry pin written by this leaf was a
                // duplicate. Do this for every leaf, including names that
                // only occur on a losing path or after a platform split.
                let view = prefs.revision(name);
                if *reads.entry(name.clone()).or_insert(view) != view {
                    return None;
                }
            }
            // A release we rejected could depend on a workspace member,
            // distinguishing two otherwise equal inputs.
            for version in fork
                .added_dependencies
                .get(&id)
                .into_iter()
                .flatten()
                .chain(solution.get(&id))
            {
                if verified.insert((name, version)) {
                    let origin = checked_registry_version(resolver, fork, name, version)?;
                    if *index.get_or_insert(origin) != origin {
                        return None;
                    }
                }
            }
            let from = targets.len();
            if let Some(version) = solution.get(&id) {
                for (dep, _) in active_dependencies(solver, &solution, id, version) {
                    targets.push(*positions.get(&dep)?);
                }
            }
            adjacency.push(from..targets.len());
        }
        let choices: Vec<_> = solver
            .partial_solution
            .extract_solution()
            .filter_map(|(package, version)| Some((*positions.get(&package)?, version)))
            .collect();
        Some(Self {
            packages,
            choices,
            targets,
            adjacency,
            index: index?.clone(),
            domain: fork.env.registry_domain(&resolver.workspace_members)?.0,
        })
    }

    /// Allocate IDs in the recipient's package store.
    fn bind(&self, fork: &mut ForkState<'_>) -> ReusedDecisions<'_> {
        let ids = self
            .packages
            .iter()
            .map(|package| fork.pubgrub.package_store.alloc(package.clone()))
            .collect::<Vec<_>>();
        let positions = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();

        debug!("Reusing {} registry decisions", self.choices.len());
        ReusedDecisions {
            entry: self,
            ids,
            positions,
        }
    }
}

pub(super) struct ReusedDecisions<'tree> {
    entry: &'tree RegistryLeaf,
    ids: Vec<Key>,
    positions: FxHashMap<Key, usize>,
}

impl ReusedDecisions<'_> {
    /// Every restored version has this registry source in the graph.
    pub(super) fn index(&self, key: Key) -> Option<&IndexUrl> {
        self.positions
            .contains_key(&key)
            .then_some(&self.entry.index)
    }

    pub(super) fn choices(this: Option<&Self>) -> impl Iterator<Item = (Key, Version)> + '_ {
        let (ids, choices) = this
            .map(|reused| (reused.ids.as_slice(), reused.entry.choices.as_slice()))
            .unwrap_or_default();
        choices
            .iter()
            .map(move |(package, version)| (ids[*package], version.clone()))
    }

    pub(super) fn dependencies<'a>(
        this: Option<&'a Self>,
        solver: &'a State<UvDependencyProvider>,
        solution: &'a FxHashMap<Key, Version>,
        package: Key,
        version: &'a Version,
    ) -> impl Iterator<Item = (Key, &'a Version)> {
        match this.and_then(|reused| Some((reused, *reused.positions.get(&package)?))) {
            None => Either::Left(active_dependencies(solver, solution, package, version)),
            Some((reused, index)) => Either::Right(
                reused.entry.targets[reused.entry.adjacency[index].clone()]
                    .iter()
                    .map(move |&pos| {
                        let id = reused.ids[pos];
                        (id, &solution[&id])
                    }),
            ),
        }
    }
}

pub(super) struct RegistryTree {
    input: RegistryState,
    leaves: Vec<RegistryLeaf>,
    reads: FxHashMap<PackageName, usize>,
    siblings: usize,
}

#[derive(Default)]
pub(super) struct RegistrySolutions {
    trees: VecDeque<Rc<RegistryTree>>,
    learning: Option<RegistryTree>,
    forks_started: u8,
    /// Number of outstanding forks when the current fork began.
    siblings: usize,
}

/// Drop a recording if the search produces more regions than we want to store.
const MAX_LEAVES: usize = 8;

impl RegistrySolutions {
    #[inline(never)]
    pub(super) fn new<IP: InstalledPackagesProvider>(
        resolver: &ResolverState<IP>,
    ) -> Option<Box<Self>> {
        resolver.can_reuse_registry_decisions().then(Box::default)
    }
    pub(super) fn begin(&mut self, siblings: usize) {
        self.siblings = siblings;
        self.forks_started = self.forks_started.saturating_add(1);
    }
    #[inline(never)]
    pub(super) fn restore<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
        prefs: &Preferences,
        next: Key,
    ) -> Option<Rc<RegistryTree>> {
        if fork.phase.started() != Some(false)
            || !resolver.external(fork.pubgrub.package_store[next].name_no_root())
        {
            return None;
        }
        if self.forks_started < MIN_FORKS {
            return None;
        }
        let input = RegistryState::read(resolver, fork, next)?;

        self.learning = None;
        if let Some(hit) = self.trees.iter().rposition(|tree| {
            tree.input == input
                && tree.reads.iter().all(|(name, view)| {
                    prefs.revision(name) == *view && registry(resolver, fork, name)
                })
        }) {
            let tree = self.trees.remove(hit)?;
            self.trees.push_back(Rc::clone(&tree));
            debug!(
                "Reusing a subtree of {} registry solutions",
                tree.leaves.len()
            );
            return Some(tree);
        }

        self.learning = Some(RegistryTree {
            input,
            leaves: Vec::new(),
            reads: FxHashMap::default(),
            siblings: self.siblings,
        });
        None
    }

    #[inline(never)]
    pub(super) fn remember<IP: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<IP>,
        fork: &ForkState<'_>,
        prefs: &Preferences,
    ) {
        let Some(mut recording) = self.learning.take() else {
            return;
        };
        if recording.leaves.len() >= MAX_LEAVES {
            return;
        }
        let Some(leaf) = RegistryLeaf::learn(resolver, fork, &mut recording.reads, prefs) else {
            return;
        };
        recording.leaves.push(leaf);
        // The original siblings remain on the stack throughout a DFS.
        // This tree is complete as soon as they are all that's left.
        if self.siblings > recording.siblings {
            self.learning = Some(recording);
            return;
        }
        debug_assert_eq!(self.siblings, recording.siblings);
        debug!(
            "Recording a subtree of {} registry solutions",
            recording.leaves.len()
        );
        if self.trees.len() >= MAX_TREES {
            self.trees.pop_front();
        }
        self.trees.push_back(Rc::new(recording));
    }
}

fn checked_registry_version<'a, IP: InstalledPackagesProvider>(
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

impl RegistryTree {
    /// Emit completed solutions in search order with this group's workspace
    /// choices and conflict markers. Leave the final solution to the caller
    /// so that it can drop the incompatibility arena before merging.
    #[inline(never)]
    pub(super) fn emit<'index>(
        &self,
        state: &mut ForkState<'index>,
        mut finish: impl FnMut(super::Resolution<'index>) -> Result<(), crate::ResolveError>,
    ) -> Result<ReusedDecisions<'_>, crate::ResolveError> {
        let (last, earlier) = self
            .leaves
            .split_last()
            .expect("only save completed subtrees");
        for leaf in earlier {
            // Reassign package IDs for each environment. They affect the
            // output graph order when releases share a version and source.
            let store = state.pubgrub.package_store.clone();
            let chosen = leaf.bind(state);
            let super::ResolvedGraph { nodes, edges } = state.resolved_graph(Some(&chosen));
            state.pubgrub.package_store = store;
            finish(super::Resolution {
                nodes,
                edges,
                pins: state.pins.clone(),
                env: state.env.narrow_environment(leaf.domain),
            })?;
        }
        state.env = state.env.narrow_environment(last.domain);
        Ok(last.bind(state))
    }
}
