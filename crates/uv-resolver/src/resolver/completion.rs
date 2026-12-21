//! Share search across existing forks during a targeted upgrade.
//!
//! Preferences in the original lock suggest an assignment. Starting at
//! the live project, propagate the forks in which each dependency can
//! be needed. Require one version per name in each fork, current files,
//! and agreement with all applicable requirements.
//!
//! Check that each choice would win in preference order under constraints
//! applied before its first decision. Uncertain forks stay with the ordinary solver.
//!
//! Reachability can include impossible paths. For example, two edges
//! active on disjoint parts of one initial fork can both carry that fork.
//! Keep the exact dependency markers in the output.

mod boundaries;
mod hints;
use uv_distribution_types::RequiresPython;
mod rank;
use boundaries::Boundaries;
use hints::Hints;
use rustc_hash::FxHashMap;
use std::{collections::VecDeque, sync::Arc};
use tracing::debug;
use uv_distribution_types::{Dist, Identifier, Requirement, RequirementSource};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::{
    MarkerTree,
    marker::local::{self, Arena, Marker},
};
use uv_pypi_types::{ConflictItem, ConflictKind, VerbatimParsedUrl};
use uv_resolver_types::{PackageNodeKind, universal_marker::encode_conflict_item};

use super::{
    FilePins, ForkState, ForkStrategy, InstalledPackagesProvider, Metadata, MetadataResponse,
    Preferences, PythonRequirement, Range, RequirementContext, RequirementExpander, Resolution,
    ResolutionDependencyEdge, ResolutionMode, ResolutionNodeId, ResolutionPackage, ResolveError,
    ResolverEnvironment, ResolverState, VersionsResponse,
};

use crate::preferences::{Entry, PreferenceSource};
use uv_distribution_types::IndexUrl;
use uv_preview::PreviewFeature;

#[derive(Clone, PartialEq, Eq, Hash)]
struct CellSet(Box<[u64]>);

impl CellSet {
    fn insert(&mut self, index: usize) {
        self.0[index / 64] |= 1 << (index % 64);
    }
    fn contains(&self, index: usize) -> bool {
        self.0[index / 64] & (1 << (index % 64)) != 0
    }
    fn combine(&self, other: &Self, operation: impl Fn(u64, u64) -> u64) -> Self {
        Self(
            self.0
                .iter()
                .zip(&other.0)
                .map(|(&a, &b)| operation(a, b))
                .collect(),
        )
    }
    fn without(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a & !b)
    }
    fn intersect(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a & b)
    }
    fn empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }
    fn overlaps(&self, other: &Self) -> bool {
        self.0.iter().zip(&other.0).any(|(a, b)| a & b != 0)
    }
    fn unite(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }
    fn matching<T>(rows: &[T], predicate: impl Fn(&T) -> bool) -> Self {
        Self(
            rows.chunks(64)
                .map(|chunk| {
                    chunk.iter().enumerate().fold(0, |word, (index, row)| {
                        word | (u64::from(predicate(row)) << index)
                    })
                })
                .collect(),
        )
    }
}

fn merge<'id>(arena: &Arena<'id>, cells: &[Marker<'id>]) -> Option<Marker<'id>> {
    match cells {
        [] => Some(arena.import(MarkerTree::FALSE)),
        [marker] => Some(*marker),
        _ => {
            let (left, right) = cells.split_at(cells.len() / 2);
            let first = merge(arena, left)?;
            let second = merge(arena, right)?;
            arena
                .is_disjoint(first, second)
                .then(|| arena.and(first.negate(), second.negate()).negate())
        }
    }
}

struct Regions<'id> {
    arena: Arena<'id>,
    cells: Vec<Marker<'id>>,
    /// Fork markers with only the Python restriction, as used by `fork_by_marker`.
    unsplit: Vec<Marker<'id>>,
    python: FxHashMap<RequiresPython, CellSet>,
    active: FxHashMap<ConflictItem, CellSet>,
    memo: FxHashMap<Marker<'id>, CellSet>,
    all: CellSet,
}

/// Conflict information shared by hint construction and every batch.
struct ConflictChecks {
    valid: MarkerTree,
    items: FxHashMap<ConflictItem, uv_normalize::ExtraName>,
}

impl ConflictChecks {
    fn new(conflicts: &uv_pypi_types::Conflicts, root: &PackageName) -> Option<Self> {
        let mut items = FxHashMap::default();
        for set in conflicts.iter() {
            for item in set.iter() {
                if item.package() != root || matches!(item.kind(), ConflictKind::Project) {
                    return None;
                }
                items
                    .entry(item.clone())
                    .or_insert_with(|| encode_conflict_item(item));
            }
        }
        let valid = uv_resolver_types::universal_marker::ConflictMarker::from_conflicts(conflicts);
        let valid =
            uv_resolver_types::universal_marker::UniversalMarker::new(MarkerTree::TRUE, valid)
                .combined();
        Some(Self { valid, items })
    }
}

impl<'id> Regions<'id> {
    const MAX_MARKERS: usize = 256;

    fn new<Installed: InstalledPackagesProvider>(
        arena: Arena<'id>,
        cells: &[Cell],
        state: &ResolverState<Installed>,
        checks: &ConflictChecks,
        check_partition: bool,
    ) -> Option<Self> {
        let valid = arena.import(checks.valid);
        // Require a partition of all valid worlds. Ambiguous cells either
        // need to be refined or handled by the regular solver.
        let wanted = arena.and(
            state.env.local_marker(&arena)?,
            arena.import(state.python_requirement.to_marker_tree()),
        );

        let all = CellSet::matching(cells, |_| true);
        let mut unsplit = Vec::with_capacity(cells.len());
        let mut domain = Vec::with_capacity(cells.len());
        for (env, python) in cells {
            let marker = arena.and(
                env.local_marker(&arena)?,
                arena.import(python.to_marker_tree()),
            );
            let marker = arena.and(marker, valid);
            if marker.is_false() {
                return None;
            }

            domain.push(marker);
            unsplit.push(arena.and(
                arena.import(env.fork_markers()?),
                arena.import(python.to_marker_tree()),
            ));
        }
        if check_partition {
            let outside = merge(&arena, &domain)?.negate();
            if !arena.is_disjoint(outside, arena.and(wanted, valid)) {
                return None;
            }
        }
        let mut python = FxHashMap::default();
        for (i, (_, requirement)) in cells.iter().enumerate() {
            let indices = python
                .entry(requirement.target().clone())
                .or_insert_with(|| CellSet::matching(cells, |_| false));
            indices.0[i / 64] |= 1 << (i % 64);
        }
        let mut regions = Self {
            python,
            arena,
            cells: domain,
            unsplit,
            active: FxHashMap::default(),
            memo: FxHashMap::default(),
            all,
        };
        for (item, extra) in &checks.items {
            let flag = regions.arena.extra(extra.clone());
            let active = regions.touches(flag)?.clone();
            // Match the individual solver's exclusions as well as the
            // marker. At most one item per conflict set remains possible
            // in the cell, including items shared by several sets.
            if check_partition
                && (active.overlaps(regions.touches(flag.negate())?)
                    || cells.iter().enumerate().any(|(i, (env, _))| {
                        active.contains(i) != env.included_by_group(item.as_ref())
                    }))
            {
                return None;
            }
            regions.active.insert(item.clone(), active);
        }
        Some(regions)
    }

    fn touches(&mut self, marker: Marker<'id>) -> Option<&CellSet> {
        // Each miss compares against every cell and can create a new
        // marked edge in the layout. Limit the distinct markers even
        // during initial partition validation.
        if self.memo.len() >= Self::MAX_MARKERS {
            return self.memo.get(&marker);
        }
        Some(self.memo.entry(marker).or_insert_with(|| {
            CellSet::matching(&self.cells, |&cell| !self.arena.is_disjoint(cell, marker))
        }))
    }
    fn feature(&self, name: &PackageName, kind: &PackageNodeKind) -> &CellSet {
        let item = match kind {
            PackageNodeKind::Base => return &self.all,
            PackageNodeKind::Extra(extra) => ConflictItem::from((name.clone(), extra.clone())),
            PackageNodeKind::Group(group) => ConflictItem::from((name.clone(), group.clone())),
        };
        self.active.get(&item).unwrap_or(&self.all)
    }
}

type Window = std::ops::Range<usize>;

pub(super) struct Batch {
    window: Window,
    solution: Solution,
}

type Release = (PackageName, Version);
type Section = (Release, PackageNodeKind);
type Cell = (ResolverEnvironment, PythonRequirement);

/// For each section, propagate only the cells newly reached.
struct Coverage {
    reached: CellSet,
    pending: Option<CellSet>,
}

/// Positive evidence from a completed fork. Avoid consulting pending
/// prefetches when deciding whether to attempt a completion.
struct Selected {
    package: ResolutionPackage,
    response: Arc<MetadataResponse>,
}

impl Selected {
    fn metadata(&self) -> Option<&Metadata> {
        if let MetadataResponse::Found(archive) = self.response.as_ref() {
            Some(&archive.metadata)
        } else {
            None
        }
    }
}

pub(super) struct Completion<'index> {
    root: (PackageName, VerbatimParsedUrl),
    cells: Vec<Cell>,
    pins: FilePins<'index>,
    selected: FxHashMap<Release, Selected>,
    tiers: Vec<Window>,
    hints: Hints,
    checks: ConflictChecks,
    boundaries: Boundaries<'index>,
    failures: u8,
    remaining: usize,
    retry: usize,
    declined: Option<(usize, usize)>,
}

impl<'index> Completion<'index> {
    const MIN_BATCH: usize = 4;
    const MAX_BATCH: usize = 2_048;
    fn exhausted(&self) -> bool {
        self.failures >= 4 || self.remaining < Self::MIN_BATCH
    }

    pub(super) fn new<Installed: InstalledPackagesProvider>(
        state: &'index ResolverState<Installed>,
        forks: &[ForkState<'_>],
    ) -> Option<Box<Self>> {
        if !state.options.complete_inherited_forks || state.recorder.is_some() {
            return None;
        }
        let root = state.workspace_members.first()?;
        let source = &state.requirements.first()?.source;
        // Batch only large inherited partitions with ordinary first-party
        // dependencies and implicit PyPI preferences. More involved source
        // and artifact coverage rules need the full per-fork solver.
        if forks.len() < u64::BITS as usize
            || state.workspace_members.len() != 1
            || !matches!(source, RequirementSource::Directory { .. })
            || state.requirements.iter().any(|requirement| {
                requirement.name != *root
                    || requirement.source != *source
                    || !requirement.marker.is_true()
            })
            || !matches!(state.options.resolution_mode, ResolutionMode::Highest)
            || !matches!(state.options.fork_strategy, ForkStrategy::RequiresPython)
            || !state.dependency_mode.is_transitive()
            || uv_preview::is_enabled(PreviewFeature::LockfileNormalization)
            || uv_preview::is_enabled(PreviewFeature::WheelVariants)
            || !state.options.artifact_environments.is_empty()
            || state.options.minimum_libc_version.is_some()
            || state.options.torch_backend.is_some()
            || state.modifiers.global_overrides().next().is_some()
            || state.modifiers.scoped_overrides().next().is_some()
            || state.constraints.specifications().next().is_some()
            || !state.urls.only(root)
            || !state.indexes.is_empty()
            || state.tags.is_some()
        {
            return None;
        }
        // Reject unsupported Python cuts before allocating a mask per target.
        let mut boundaries = Boundaries::new(state.python_requirement.target());
        for fork in forks {
            boundaries.check(fork.env.fork_markers()?)?;
        }
        let mut tiers = Vec::with_capacity(forks.len());
        for tier in forks
            .chunk_by(|a, b| super::cmp_requires_python(&a.env, &b.env).is_eq())
            .rev()
        {
            let start = tiers.len();
            let end = start + tier.len();
            tiers.resize(end, start..end);
        }
        if state.preferences.by_name().next().is_none()
            || state
                .preferences
                .by_name()
                .any(|(_, entries)| entries.iter().any(|e| e.source() != PreferenceSource::Lock))
        {
            return None;
        }
        let cells: Vec<_> = forks
            .iter()
            .rev()
            .map(|f| (f.env.clone(), f.python_requirement.clone()))
            .collect();
        let checks = ConflictChecks::new(&state.conflicts, root)?;
        let hints = local::scope(|arena| {
            let mut partition = Regions::new(arena, &cells, state, &checks, true)?;
            Hints::new(&cells, state, &mut partition)
        })?;
        Some(Box::new(Self {
            root: (root.clone(), source.to_verbatim_parsed_url()?),
            tiers,
            hints,
            checks,
            boundaries,
            failures: 0,
            // Across the entire solve, bound speculative work even when
            // every attempt discovers a new release or emits a small batch.
            remaining: cells.len().saturating_mul(16),
            retry: 0,
            declined: None,
            cells,
            selected: FxHashMap::default(),
            pins: FilePins::default(),
        }))
    }

    /// Remember relevant metadata only after ordinary search has consumed it.
    pub(super) fn observe(
        &mut self,
        resolution: &Resolution,
        pins: &FilePins<'index>,
    ) -> Option<()> {
        if self.exhausted() {
            return None;
        }
        for (package, version) in &resolution.nodes {
            if !package.kind.is_base() {
                continue;
            }
            let key = (package.name.clone(), version.clone());

            if let Some(previous) = self.selected.get(&key) {
                if previous.package != *package {
                    return None;
                }
                continue;
            }
            let (registration, _) = pins.metadata(&package.name, version)?;
            if pins.variants_json(&package.name, version).is_some() {
                return None;
            }
            let selected = Selected {
                package: package.clone(),
                response: registration.wait(),
            };
            let metadata = selected.metadata()?;
            if metadata.name != key.0 || metadata.version != key.1 {
                return None;
            }
            self.pins.copy_from(pins, key.clone())?;

            self.selected.insert(key, selected);
        }
        Some(())
    }
}

type Assignments = FxHashMap<PackageName, FxHashMap<Version, CellSet>>;

enum Proof<T> {
    Complete(T),
    Needs(CellSet),
}
impl Completion<'_> {
    /// Check every selected distribution using the same file selector and
    /// Python tests as individual forks, without opening any new listings.
    fn files<Installed: InstalledPackagesProvider>(
        &self,
        release: &Release,
        regions: &mut Regions<'_>,
        used: &CellSet,
        state: &ResolverState<Installed>,
        preferences: &Preferences,
    ) -> Option<()> {
        let (name, version) = release;
        let metadata = self.selected.get(release)?.metadata()?;
        let pins = &self.pins;
        if let Some(required) = metadata.requires_python.as_ref() {
            for (target, cells) in &regions.python {
                if used.overlaps(cells) && !target.is_contained_by(required) {
                    return None;
                }
            }
        }
        if Some(name) == state.workspace_members.first() {
            return Some(());
        }
        let versions = state.index.implicit().get(name)?;
        let VersionsResponse::Found(maps) = versions.as_ref() else {
            return None;
        };
        let [map] = maps.as_slice() else {
            return None;
        };
        // The file selector substitutes a local version only for its
        // matching public version. Check keys without opening any files.
        let local_alternative = map.local()
            && map
                .versions()
                .any(|other| other.is_local() && other.clone().without_local() == *version);
        if version.is_local()
            || local_alternative
            || !matches!(map.index()?, IndexUrl::Pypi(_))
            || !state.installed_packages.get_packages(name).is_empty()
        {
            return None;
        }

        // All remaining versions are reached through at least one current
        // preference. A single viable one suffices. For example, an original
        // lock pin can select a prerelease even if a fork pin cannot.
        rank::viable_entry(preferences.get(name), version)?;
        let strategy = state.selector.prerelease_strategy();
        let mode = if version.any_prerelease() {
            let (mode, allowed) = strategy.permission(name, &regions.arena)?;
            if !allowed.negate().is_false() && used.overlaps(regions.touches(allowed.negate())?) {
                return None;
            }
            mode
        } else {
            // A public stable release has no pre-release check, and
            // local alternatives have already been excluded above.
            crate::prerelease::PrereleaseSelection::Disallow
        };
        let range = Range::singleton(version.clone());
        // A singleton range and the absence of local alternatives make the
        // file choice independent of marker ranking. The prerelease mode is
        // valid everywhere in the region returned above.
        let candidate = state.selector.get_preferred(
            name,
            &range,
            maps,
            preferences,
            &state.installed_packages,
            true,
            None,
            mode,
            &state.env,
            None,
        )?;
        let distribution = candidate.compatible()?;
        let (file, metadata_id) = pins.dist_and_id(name, version)?;
        if distribution.for_installation().to_owned().distribution_id() != file.distribution_id()
            || distribution.for_resolution().distribution_id() != *metadata_id
        {
            return None;
        }
        for (target, cells) in &regions.python {
            if used.overlaps(cells)
                && (distribution
                    .requires_python()
                    .is_some_and(|required| !target.is_contained_by(required))
                    || !distribution.matches_python_upper_bound(target))
            {
                return None;
            }
        }
        Some(())
    }

    fn root(&self, name: &PackageName) -> Option<Release> {
        let mut roots = self
            .selected
            .keys()
            .filter(|(candidate, _)| candidate == name);
        let release = roots.next()?;
        roots.next().is_none().then(|| release.clone())
    }
}

fn features(requirement: &Requirement) -> impl Iterator<Item = PackageNodeKind> {
    std::iter::once(PackageNodeKind::Base)
        .chain(
            requirement
                .extras
                .iter()
                .cloned()
                .map(PackageNodeKind::Extra),
        )
        .chain(
            requirement
                .groups
                .iter()
                .cloned()
                .map(PackageNodeKind::Group),
        )
}

/// One solution shared across cells. Each row carries its reachability mask.
struct Solution {
    unproved: CellSet,
    nodes: Vec<((ResolutionPackage, Version), CellSet)>,
    edges: FxHashMap<ResolutionDependencyEdge, CellSet>,
}

struct Layout {
    sections: indexmap::IndexMap<Section, Coverage>,
    bounds: rank::Bounds,
    queue: VecDeque<ResolutionNodeId>,
    edges: FxHashMap<ResolutionDependencyEdge, CellSet>,
}

impl Layout {
    fn edge(
        &mut self,
        from: Option<ResolutionNodeId>,
        target: Section,
        marker: MarkerTree,
        area: &CellSet,
    ) {
        if area.empty() {
            return;
        }
        let section = self.sections.entry(target);
        let to = ResolutionNodeId(section.index());
        section
            .and_modify(|coverage| {
                let delta = area.without(&coverage.reached);
                if !delta.empty() {
                    coverage.reached.unite(&delta);
                    if let Some(pending) = &mut coverage.pending {
                        pending.unite(&delta);
                    } else {
                        self.queue.push_back(to);
                        coverage.pending = Some(delta);
                    }
                }
            })
            .or_insert_with(|| {
                self.queue.push_back(to);
                Coverage {
                    reached: area.clone(),
                    pending: Some(area.clone()),
                }
            });
        let edge = ResolutionDependencyEdge { from, to, marker };
        self.edges
            .entry(edge)
            .and_modify(|scope| scope.unite(area))
            .or_insert_with(|| area.clone());
    }
}

impl Completion<'_> {
    /// Use the ordinary requirement expander. Keep the original dependency
    /// markers on the emitted edges.
    fn layout<Installed: InstalledPackagesProvider>(
        &self,
        state: &ResolverState<Installed>,
        preferences: &Preferences,
        window: Window,
        regions: &mut Regions<'_>,
    ) -> Option<Proof<Solution>> {
        let root = self.root(state.workspace_members.first()?)?;
        let modifiers = &state.modifiers;
        if modifiers.is_excluded(&root.0) {
            return None;
        }
        let mut boundaries = self.boundaries.clone();
        let expander = RequirementExpander::new(
            &state.constraints,
            modifiers,
            &state.env,
            &state.python_requirement,
        );
        let mut layout = Layout {
            sections: indexmap::IndexMap::new(),
            bounds: rank::Bounds::new(preferences),
            queue: VecDeque::new(),
            edges: FxHashMap::default(),
        };
        for requirement in expander.expand(&state.requirements, RequirementContext::Root) {
            for kind in features(&requirement) {
                let scope = regions.feature(&root.0, &kind);

                layout.edge(None, (root.clone(), kind), requirement.marker, scope);
            }
        }
        let mut missing = CellSet::matching(&regions.cells, |_| false);
        let mut expanded = FxHashMap::default();
        while let Some(id) = layout.queue.pop_front() {
            let (key, coverage) = layout.sections.get_index_mut(id.0)?;
            let section = key.clone();
            let scope = coverage
                .pending
                .take()
                .expect("queued sections have pending regions");
            let from = Some(id);
            let (key, kind) = &section;
            let (name, version) = key;
            let Some(metadata) = self.selected.get(key).and_then(Selected::metadata) else {
                missing.unite(&scope);
                continue;
            };
            if modifiers.has_scoped_package(name) {
                return None;
            }
            let (raw, role) = super::metadata_section(metadata, name, version, kind);
            for entry in raw {
                boundaries.check(entry.marker)?;
                // Recursive project extras must be expanded in the individual
                // environment, with its conflict exclusions in effect.
                if (entry.name == root.0 && !entry.extras.is_empty())
                    || modifiers.is_excluded(&entry.name)
                {
                    return None;
                }
            }
            let requirements = expanded.entry(id).or_insert_with(|| {
                expander
                    .expand(raw, role)
                    .map(std::borrow::Cow::into_owned)
                    .collect::<Vec<_>>()
            });
            // Even if both sides would choose the same version, retain the
            // new fork boundary that a subsequent lock check will expect.
            let mut siblings = FxHashMap::<_, Vec<_>>::default();
            for requirement in requirements.iter() {
                // Charge the marker before comparing siblings against every cell.
                // Also limit repeated entries sharing the same marker.
                let markers = siblings.entry(&requirement.name).or_default();
                if markers.len() == Regions::MAX_MARKERS {
                    return None;
                }
                regions.touches(regions.arena.import(requirement.marker))?;
                markers.push(requirement.marker);
            }
            for markers in siblings.values() {
                // If no split is possible at the project's Python minimum,
                // none is possible at a higher minimum in an individual fork.
                if !super::fork_on_markers(markers.iter().copied(), &state.python_requirement) {
                    continue;
                }
                let arena = &regions.arena;
                for (i, &cell) in regions.unsplit.iter().enumerate() {
                    if !scope.contains(i) || missing.contains(i) {
                        continue;
                    }
                    let crosses = markers.iter().any(|&marker| {
                        let marker = arena.import(marker);
                        !arena.is_disjoint(cell, marker)
                            && !arena.is_disjoint(cell, marker.negate())
                    });
                    if !crosses {
                        continue;
                    }
                    // RequirementExpander removes siblings disjoint from
                    // either the fork or its Python versions before the
                    // ordinary solver decides whether to split on this name.
                    let (env, python) = &self.cells[window.start + i];
                    let py = arena.import(python.to_marker_tree());
                    let env = arena.import(env.fork_markers()?);
                    let applicable = markers.iter().copied().filter(|&marker| {
                        let marker = arena.import(marker);
                        !arena.is_disjoint(env, marker) && !arena.is_disjoint(py, marker)
                    });
                    if super::fork_on_markers(applicable, python) {
                        missing.insert(i);
                    }
                }
            }
            for requirement in requirements.iter() {
                let marker = regions.arena.import(requirement.marker);
                let mut left = scope.intersect(regions.touches(marker)?);
                if left.empty() {
                    continue;
                }
                let RequirementSource::Registry {
                    specifier,
                    index: None,
                    conflict: None,
                } = &requirement.source
                else {
                    return None;
                };
                let range = Range::from(specifier.clone());
                if !requirement.groups.is_empty() || requirement.name == root.0 {
                    return None;
                }
                if requirement.name == *name {
                    // A self-dependency can introduce a proxy that tries another
                    // version and splits the fork before deciding the base package.
                    return None;
                }
                layout
                    .bounds
                    .insert(&root.0, &section, requirement, &range, &left);
                let mut choose = |version: &Version, area: &CellSet| {
                    let child = (requirement.name.clone(), version.clone());
                    for kind in features(requirement) {
                        let target = (child.clone(), kind);
                        layout.edge(from, target, requirement.marker, area);
                    }
                };
                {
                    for (version, ref scope) in
                        self.hints.versions(&requirement.name, window.clone())
                    {
                        if !left.overlaps(scope) {
                            continue;
                        }
                        if range.contains(version) {
                            choose(version, &left.intersect(scope));
                            left = left.without(scope);
                        }
                    }
                }
                if !left.empty() {
                    // Where no inherited pin wins, require an existing
                    // preference and agreement of *all* applicable choices.
                    let mut matches = preferences
                        .get(&requirement.name)
                        .iter()
                        .map(|entry| entry.pin().version())
                        .filter(|version| range.contains(version));
                    if let Some(first) = matches.next().filter(|&v| matches.all(|other| other == v))
                    {
                        choose(first, &left);
                    } else {
                        missing.unite(&left);
                    }
                }
            }
        }
        if !missing.empty() {
            return Some(Proof::Needs(missing));
        }
        let mut assignments = Assignments::default();
        for ((key, kind), coverage) in &layout.sections {
            let scope = &coverage.reached;
            if kind.is_base() {
                self.files(key, regions, scope, state, preferences)?;
                let versions = assignments.entry(key.0.clone()).or_default();
                if versions.values().any(|previous| scope.overlaps(previous)) {
                    return None;
                }
                versions.insert(key.1.clone(), scope.clone());
            }
        }

        for name in assignments.keys() {
            for entry in preferences.get(name) {
                boundaries.check(entry.marker().pep508())?;
            }
        }
        let unproved = layout.bounds.compare(
            regions,
            &root.0,
            &assignments,
            preferences,
            self.cells[window].iter().map(|(env, _)| env),
        )?;
        let nodes = layout
            .sections
            .into_iter()
            .map(|((id, kind), coverage)| {
                let package = ResolutionPackage {
                    kind,
                    ..self.selected.get(&id)?.package.clone()
                };
                Some(((package, id.1), coverage.reached))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Proof::Complete(Solution {
            unproved,
            nodes,
            edges: layout.edges,
        }))
    }
}

impl<'index> Completion<'index> {
    pub(super) fn emit(
        &self,
        batch: Batch,
        mut publish: impl FnMut(Resolution, &FilePins<'index>) -> Result<(), ResolveError>,
    ) -> Result<(), ResolveError> {
        batch.solution.emit(
            self.cells[batch.window].iter().map(|cell| &cell.0),
            &self.root,
            |r| publish(r, &self.pins),
        )
    }
}

impl Solution {
    fn emit<'env>(
        &self,
        environments: impl Iterator<Item = &'env ResolverEnvironment>,
        root: &(PackageName, VerbatimParsedUrl),
        mut publish: impl FnMut(Resolution) -> Result<(), ResolveError>,
    ) -> Result<(), ResolveError> {
        let mut indices = vec![ResolutionNodeId(0); self.nodes.len()];
        for (local, env) in environments.enumerate() {
            // The ordinary URL search checks that the workspace member still
            // exists in each fork. Cached metadata cannot establish this.
            let (name, url) = root;
            let _ = Dist::from_url(name.clone(), url.clone())?;
            let mut nodes = Vec::new();
            for (index, (node, scope)) in self.nodes.iter().enumerate() {
                if scope.contains(local) {
                    indices[index] = ResolutionNodeId(nodes.len());
                    nodes.push(node.clone());
                }
            }
            let edges = self
                .edges
                .iter()
                .filter(|(_, scope)| scope.contains(local))
                .map(|(edge, _)| ResolutionDependencyEdge {
                    from: edge.from.map(|kind| indices[kind.0]),
                    to: indices[edge.to.0],
                    marker: edge.marker,
                })
                .collect();
            publish(Resolution {
                nodes,
                edges,
                env: env.clone(),
            })?;
        }
        Ok(())
    }
}

impl Completion<'_> {
    fn prove<Installed: InstalledPackagesProvider>(
        &self,
        state: &ResolverState<Installed>,
        preferences: &Preferences,
        window: Window,
    ) -> Option<Proof<Solution>> {
        local::scope(|arena| {
            // We checked the full partition when constructing Completion.
            let mut regions = Regions::new(
                arena,
                &self.cells[window.clone()],
                state,
                &self.checks,
                false,
            )?;
            self.layout(state, preferences, window, &mut regions)
        })
    }

    /// Call only between independent initial forks. The stack still
    /// contains the tail of the original initial forks in solve order.
    pub(super) fn batch<Installed: InstalledPackagesProvider>(
        &mut self,
        state: &ResolverState<Installed>,
        preferences: &Preferences,
        pending: usize,
    ) -> Option<Batch> {
        let start = self.cells.len().checked_sub(pending)?;
        let known = self.selected.len();
        if self.exhausted()
            || start < self.retry
            || self
                .declined
                .is_some_and(|(retry, n)| start < retry && known == n)
        {
            return None;
        }
        let tier = self.tiers.get(start)?.end;
        // Bound the width of every reachability and edge mask. Even
        // with many more inherited forks, a batch needs at most 256
        // bytes per mask. Later calls can process the remaining forks.
        let mut end = start + pending.min(Self::MAX_BATCH);
        for _ in 0..3 {
            if end - start < Self::MIN_BATCH {
                return None;
            }
            self.remaining = self.remaining.checked_sub(end - start)?;
            match self.prove(state, preferences, start..end) {
                Some(Proof::Complete(solution)) => {
                    if let Some((first, retry)) = solution.unproved.first_run(start..end) {
                        self.retry = retry;
                        end = first;
                    }
                    debug!(
                        start,
                        end,
                        accepted = end > start,
                        "Verifying remaining forks"
                    );
                    if end == start {
                        return None;
                    }
                    self.failures = 0;
                    return Some(Batch {
                        window: start..end,
                        solution,
                    });
                }
                Some(Proof::Needs(missing)) => {
                    let (first, retry) = missing.first_run(start..end)?;
                    self.declined = Some((retry, known));
                    if first == start {
                        return None;
                    }
                    end = first;
                }
                None if tier < end => end = tier,
                None => {
                    self.failures += 1;
                    self.declined = Some((end, known));
                    debug!(start, end, accepted = false, "Verifying remaining forks");
                    return None;
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use uv_pep508::UnnamedRequirementUrl;

    #[test]
    fn emitting_a_fork_checks_the_workspace_member() {
        let env = ResolverEnvironment::universal(Vec::new());
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (path, exists) in [
            (base.to_owned(), true),
            (base.join("Cargo.toml/member"), false),
        ] {
            let root = (
                "member".parse().unwrap(),
                VerbatimParsedUrl::parse_absolute_path(path).unwrap(),
            );
            let mut published = 0;
            let result = Solution {
                unproved: CellSet(Box::default()),
                nodes: Vec::new(),
                edges: FxHashMap::default(),
            }
            .emit(std::iter::once(&env), &root, |_| {
                published += 1;
                Ok(())
            });
            assert_eq!(published, usize::from(exists));
            if exists {
                result.unwrap();
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("Distribution not found")
                );
            }
        }
    }
}
