//! Project a solved initial fork onto a smaller set of root extras.
//!
//! Each root extra marks the positive dependency edges reachable from it.
//! OR propagates these marks through diamonds and cycles. Keeping roots R
//! therefore keeps precisely the edges whose marks intersect R.
//!
//! This preserves feasibility when dependencies are additive. To preserve
//! upgrades too, require the selected version to be an eligible preference
//! in *this* fork. If another preference would rank higher, every edge that
//! could first request that name must exclude it. Then no first differing
//! decision is possible, even if the package priorities change.
use super::{
    ConflictItem, ForkState, FxHashMap, FxHashSet, Identifier, IndexUrl, InstalledPackagesProvider,
    MarkerTree, MetadataRequests, MetadataResponse, Ordering, PackageName, PackageNodeKind,
    PendingFork, Preferences, PreviewFeature, PubGrubPackageInner, Range, Resolution,
    ResolutionGraphBuilder, ResolutionMode, ResolverEnvironment, ResolverState, UniversalMarker,
    VecDeque, Version, VersionsResponse, debug,
};
use crate::candidate_selector::CandidateDist;
use crate::preferences::PreferenceSource;
use crate::prerelease::PrereleaseSelection;
use crate::version_map::VersionMapDistHandle;
use indexmap::IndexSet;
use petgraph::graph::EdgeIndex;
use rustc_hash::FxBuildHasher;
use uv_distribution_types::RequirementSource;
use uv_normalize::ExtraName;
use uv_pep508::MarkerTreeKind;
use uv_pypi_types::{ConflictSet, VerbatimParsedUrl};

const COMMON: u64 = 1 << 63;
const MAX_GRAPH_ITEMS: usize = 1_500_000;

type Assignment = (MarkerTree, u64);
type GraphEdge = (EdgeIndex, MarkerTree, u64);

#[derive(PartialEq, Eq, Hash)]
struct Pin {
    name: PackageName,
    index: Option<IndexUrl>,
    version: usize,
    support: u64,
    check: bool,
}

/// Many donors use the same pins and merged edges. Keep one copy and
/// limit how much space can survive after a region's donors are released.
struct Table<T>(IndexSet<T, FxBuildHasher>);
impl<T: Eq + std::hash::Hash> Table<T> {
    fn intern(&mut self, value: T) -> Option<u32> {
        if self.0.len() >= MAX_GRAPH_ITEMS {
            return None;
        }
        u32::try_from(self.0.insert_full(value).0).ok()
    }
    fn get(&self, i: u32) -> &T {
        &self.0[i as usize]
    }
}

pub(super) struct Projections<'r> {
    project: PackageName,
    members: &'r FxHashMap<PackageName, VerbatimParsedUrl>,
    bits: FxHashMap<ConflictItem, u64>,
    sets: Vec<u64>,
    extras: FxHashMap<ExtraName, u64>,
    group_mask: u64,
    regions: FxHashMap<MarkerTree, Region>,
    preferences: FxHashMap<PackageName, Choices>,
    budget: usize,
    pins: Table<Pin>,
    edges: Table<GraphEdge>,
    epoch: usize,
    start: Option<Assignment>,
}

#[derive(Default)]
struct Region {
    pending: FxHashSet<u64>,
    donors: Vec<Donor>,
}

#[derive(Default)]
struct Choices {
    versions: Vec<Preferred>,
    prefetch: Vec<usize>,
}
struct Preferred {
    version: Version,
    from_lock: FxHashSet<MarkerTree>,
    scopes: FxHashSet<MarkerTree>,
}
impl Choices {
    fn add(&mut self, marker: MarkerTree, version: &Version, from_lock: bool) -> (usize, bool) {
        let i = self
            .versions
            .iter()
            .position(|v| {
                v.version == *version && v.version.release().len() == version.release().len()
            })
            .unwrap_or_else(|| {
                self.versions.push(Preferred {
                    version: version.clone(),
                    from_lock: FxHashSet::default(),
                    scopes: FxHashSet::default(),
                });
                self.versions.len() - 1
            });
        let new = self.versions[i].scopes.insert(marker);
        if from_lock {
            self.versions[i].from_lock.insert(marker);
        }
        (i, new)
    }
}

/// A preference newer than the one selected in the donating solution.
struct Alternative {
    version: usize,
    /// Roots that could require a range admitting this version.
    admitted: u64,
    /// Roots that exclude it before any registry decision.
    excluded_first: u64,
}

type Alternatives = FxHashMap<PackageName, Vec<Alternative>>;

struct Donor {
    at: Assignment,
    queries: FxHashMap<u64, u64>,
    allowed: Alternatives,
    prefetch: u64,
    pins: Vec<u32>,
    edges: Vec<u32>,
    cost: usize,
    blocked: Option<(usize, u64)>,
}

/// Discarded after mapping the solver's IDs to the merged graph.
pub(super) struct Certificate {
    donor: Donor,
    nodes: FxHashMap<(PackageName, PackageNodeKind), u64>,
    local: Vec<(MarkerTree, u64)>,
    pub(super) merged: Vec<EdgeIndex>,
}
impl<'r> Projections<'r> {
    #[inline(never)]
    pub(super) fn new<I: InstalledPackagesProvider>(
        resolver: &'r ResolverState<I>,
        initial: &[PendingFork<'_>],
    ) -> Option<Box<Self>> {
        let r = resolver;
        if initial.len() < 2
            || r.conflicts.is_empty()
            || !matches!(r.options.resolution_mode, ResolutionMode::Highest)
            // Wheel coverage depends on the paths discovered at the time of
            // selection. Dropping an extra can expose a different path first
            // and require another platform split even for a preferred version.
            || !r.options.artifact_environments.is_empty()
            || r.tags.is_some()
            || r.recorder.is_some()
            || r.variants_target.is_some()
            || r.dependency_mode.is_direct()
            || !r.indexes.is_empty()
            // The local-version flag used by the certificate covers releases
            // from the simple index. Merged find-links releases can also
            // require a platform split.
            || r.locations.flat_indexes().next().is_some()
            || uv_preview::is_enabled(PreviewFeature::WheelVariants)
        {
            return None;
        }
        // Only the conflicting extras on one member can vary. All other
        // members must be plain, unconditional roots at fixed directory sources.
        let project = r
            .conflicts
            .iter()
            .flat_map(ConflictSet::iter)
            .next()?
            .package();
        let members = r.urls.fixed_members()?;
        let mut required = FxHashSet::default();
        for req in &r.requirements {
            let member = members.get(&req.name)?;
            if !req.marker.is_true()
                || !matches!(req.source, RequirementSource::Directory { .. })
                || req.source.to_verbatim_parsed_url()?.parsed_url != member.parsed_url
                || (req.name != *project && (!req.extras.is_empty() || !req.groups.is_empty()))
            {
                return None;
            }
            required.insert(&req.name);
        }
        if !required.contains(project) || required.len() != members.len() {
            return None;
        }
        // The solved edges already include constraints and overrides. Allow
        // registry bounds on other names that apply in the same marker region
        // regardless of which conflicting extras are enabled.
        let modifiers = r
            .constraints
            .requirements()
            .chain(r.modifiers.global_overrides())
            .chain(r.modifiers.scoped_overrides());
        for req in modifiers {
            if members.contains_key(&req.name)
                || !req.extras.is_empty()
                || !req.groups.is_empty()
                || !matches!(req.source, RequirementSource::Registry { index: None, .. })
                || req.marker.without_extras() != req.marker
            {
                return None;
            }
        }
        let mut bits = FxHashMap::default();
        let mut extras = FxHashMap::default();
        let mut group_mask = 0;
        for item in r.conflicts.iter().flat_map(ConflictSet::iter) {
            if item.package() != project || bits.len() >= 63 {
                return None;
            }
            let next = 1 << bits.len();
            let bit = *bits.entry(item.clone()).or_insert(next);
            if let Some(extra) = item.extra() {
                extras.insert(extra.clone(), bit);
            } else if item.group().is_some() {
                group_mask |= bit;
            } else {
                return None;
            }
        }
        if extras.is_empty() {
            return None;
        }
        let sets = r
            .conflicts
            .iter()
            .map(|set| set.iter().fold(0, |mask, item| mask | bits[item]))
            .collect::<Vec<u64>>();
        let mut regions = FxHashMap::<_, Region>::default();
        for fork in initial {
            if let Some((key, active)) = fork.state.env.conflict_assignment(&bits, &sets) {
                regions.entry(key).or_default().pending.insert(active);
            }
        }
        regions.retain(|_, region| region.pending.len() > 1);
        if regions.is_empty() {
            return None;
        }
        let mut preferences = FxHashMap::<_, Choices>::default();
        let env = ResolverEnvironment::universal(Vec::new());
        for (name, pins) in r.preferences.iter() {
            let bucket = preferences.entry(name.clone()).or_default();
            let policy = r.selector.prerelease_strategy().selection(name, &env);
            let mut eligible = Vec::new();
            for (marker, _, source, v) in pins {
                let marker = marker.pep508();
                let (i, _) = bucket.add(marker, v, source == PreferenceSource::Lock);
                if v.any_prerelease() {
                    match policy {
                        PrereleaseSelection::Disallow => continue,
                        PrereleaseSelection::PreferStable
                            if source == PreferenceSource::Resolver =>
                        {
                            continue;
                        }
                        _ => (),
                    }
                }
                // Prefetch runs over the whole marker space.
                eligible.push((marker.is_false(), i));
            }
            {
                // Pins already follow version order. Try matching markers first.
                eligible.sort_by_key(|&(last, _)| last);
                let mut seen = vec![false; bucket.versions.len()];
                for (_, i) in eligible {
                    if !std::mem::replace(&mut seen[i], true) {
                        bucket.prefetch.push(i);
                    }
                }
            }
        }
        Some(Box::new(Self {
            project: project.clone(),
            members,
            bits,
            sets,
            extras,
            group_mask,
            regions,
            preferences,
            budget: MAX_GRAPH_ITEMS,
            start: None,
            pins: Table(IndexSet::default()),
            edges: Table(IndexSet::default()),
            epoch: 0,
        }))
    }

    fn supplier(&self, extra: Option<&ExtraName>) -> u64 {
        extra
            .and_then(|x| self.extras.get(x))
            .copied()
            .unwrap_or(COMMON)
    }

    #[inline(never)]
    pub(super) fn certify<I: InstalledPackagesProvider>(
        &self,
        r: &ResolverState<I>,
        s: &ForkState<'_>,
        requests: &MetadataRequests,
    ) -> Option<Box<Certificate>> {
        let at = s.env.conflict_assignment(&self.bits, &self.sets)?;
        if self.start != Some(at) {
            return None;
        }
        let region = self.regions.get(&at.0)?;
        let needed = self.budget > 0
            && region
                .pending
                .iter()
                .any(|other| can_remove_extras(at.1, *other, self.group_mask));
        if !needed {
            return None;
        }
        let mut queries = FxHashMap::<_, u64>::default();
        let solution: FxHashMap<_, _> = s.pubgrub.partial_solution.extract_solution().collect();
        let mut present = 0;
        let mut remaining = MAX_GRAPH_ITEMS;
        for (&id, version) in &solution {
            let PubGrubPackageInner::Package { name, kind, marker } = &*s.pubgrub.package_store[id]
            else {
                continue;
            };
            let workspace = self.members.contains_key(name);
            if !marker.is_true() {
                if workspace {
                    return None;
                }
                continue;
            }
            if name != &self.project && !kind.is_base() {
                if workspace || kind.group().is_some() {
                    return None;
                }
                continue;
            }
            let response = s.pins.metadata(name, version)?.0.wait();
            let MetadataResponse::Found(archive) = &*response else {
                return None;
            };
            let deps = if let PackageNodeKind::Group(group) = kind {
                // Both forks include the same groups. Require unconditional
                // dependencies and exclude recursive requests for the project.
                let deps = archive.metadata.dependency_groups.get(group)?.as_ref();
                if deps.iter().any(|d| {
                    self.members.contains_key(&d.name)
                        || !d.groups.is_empty()
                        || !d.marker.is_true()
                }) {
                    return None;
                }
                deps
            } else {
                archive.metadata.requires_dist.as_ref()
            };
            for d in deps {
                if let Some(src) = self.members.get(&d.name)
                    && (name != &self.project || d.name != self.project)
                {
                    // A member may point at another plain, globally required
                    // base. It cannot activate an extra or change its URL.
                    if !workspace
                        || d.source.to_verbatim_parsed_url()?.parsed_url != src.parsed_url
                        || !d.extras.is_empty()
                        || !d.groups.is_empty()
                        || !d.marker.without_extras().is_true()
                    {
                        return None;
                    }
                } else if !matches!(d.source, RequirementSource::Registry { index: None, .. }) {
                    return None;
                }
            }
            if !workspace
                && (s.source(name, version).0.is_some()
                    || !r.installed_packages.get_packages(name).is_empty())
            {
                return None;
            }
            if name != &self.project {
                continue;
            }

            let supplier = self.supplier(kind.extra());
            present |= supplier;
            // Overapproximate the recursive extra expansion, including
            // unreachable environments and effects filtered by excludes.
            let mut pending = vec![kind.extra()];
            let mut seen = FxHashSet::default();
            while let Some(active) = pending.pop() {
                if !seen.insert(active) {
                    continue;
                }
                remaining = remaining.checked_sub(deps.len())?;
                for d in deps.iter().filter(|d| d.name == self.project) {
                    if may_activate(d.marker, active) {
                        *queries.entry(supplier).or_default() |= self.supplier(active);
                        pending.extend(d.extras.iter().map(Some));
                    }
                }
            }
        }
        if present != (at.1 & !self.group_mask) | COMMON {
            return None;
        }
        let root = *solution
            .keys()
            .find(|&&id| matches!(&*s.pubgrub.package_store[id], PubGrubPackageInner::Root(_)))?;
        let mut seeds = FxHashMap::default();
        let mut common = false;
        let mut graph = FxHashMap::<_, Vec<_>>::default();
        let mut reach = FxHashMap::<_, u64>::default();
        let mut queue = VecDeque::new();
        for (&id, version) in &solution {
            for dep in s.pubgrub.dependencies(id) {
                if id != dep.dependent || !dep.dependent_versions.contains(version) {
                    continue;
                }
                let range = dep.dependency_versions?;
                if !range.contains(solution.get(&dep.dependency)?) || dep.dependency == root {
                    return None;
                }
                let child = dep.dependency;
                graph.entry(id).or_default().push((child, range));
                if id == root {
                    let seed = match &*s.pubgrub.package_store[child] {
                        PubGrubPackageInner::Group {
                            name,
                            marker: MarkerTree::TRUE,
                            ..
                        } if name == &self.project => COMMON,
                        PubGrubPackageInner::Extra {
                            name,
                            extra,
                            marker: MarkerTree::TRUE,
                        } if name == &self.project => self.supplier(Some(extra)),
                        PubGrubPackageInner::Package {
                            name,
                            kind,
                            marker: MarkerTree::TRUE,
                        } if self.members.contains_key(name) && kind.is_base() => COMMON,
                        _ => return None,
                    };
                    common |= seed == COMMON;
                    seeds.insert(child, seed);
                    reach.insert(child, seed);
                    queue.push_back((child, seed));
                }
            }
        }
        // Every root request has an unconditional marker. Require one
        // that will survive any choice of conflict extras. An extra request
        // also emits an edge to the base, so the root-to-base edge is common.
        if !common {
            return None;
        }
        while let Some((id, bits)) = queue.pop_front() {
            for &(child, _) in graph.get(&id).into_iter().flatten() {
                let seen = reach.entry(child).or_default();
                let delta = bits & !*seen;
                if delta != 0 && *seen & COMMON == 0 {
                    *seen |= delta;
                    queue.push_back((child, delta));
                }
            }
        }
        for mask in reach.values_mut() {
            if *mask & COMMON != 0 {
                *mask = COMMON;
            }
        }
        let mut nodes = FxHashMap::default();
        let mut allowed = Alternatives::default();
        let mut proxies = FxHashSet::default();
        for (&id, version) in &solution {
            if id == root {
                continue;
            }
            let support = *reach.get(&id)?;
            let package = &s.pubgrub.package_store[id];
            if !matches!(&**package, PubGrubPackageInner::Package { kind, marker, .. }
                if kind.is_base() && marker.is_true())
                && let Some(name) = package.name_no_root()
            {
                proxies.insert(name);
            }
            let PubGrubPackageInner::Package {
                name,
                kind,
                marker: MarkerTree::TRUE,
            } = &*s.pubgrub.package_store[id]
            else {
                continue;
            };
            nodes.insert((name.clone(), kind.clone()), support);
            if self.members.contains_key(name) {
                // Also rules out indirect activation of a conflicting root.
                if support != self.supplier(kind.extra()) {
                    return None;
                }
            } else if kind.is_base()
                && let Some(choices) = self.preferences.get(name)
            {
                for (i, alt) in choices.versions.iter().enumerate() {
                    if &alt.version > version {
                        allowed.entry(name.clone()).or_default().push(Alternative {
                            version: i,
                            admitted: 0,
                            excluded_first: 0,
                        });
                    }
                }
            }
        }
        let mut incoming = FxHashMap::<_, Vec<_>>::default();
        // The project's direct URL gives its base, groups and extras priority
        // over registry packages. A retained edge from that root constrains the
        // first registry decision, unless a proxy could decide the name first.
        let project_first = !allowed.is_empty() && s.fork_urls.contains_key(&self.project);
        for (parent, deps) in graph {
            let first = project_first
                && s.pubgrub.package_store[parent].name_no_root() == Some(&self.project);
            for (child, range) in deps {
                let Some(name) = s.pubgrub.package_store[child]
                    .name_no_root()
                    .filter(|&n| !self.members.contains_key(n))
                else {
                    continue;
                };
                let roots = if parent == root {
                    seeds[&child]
                } else {
                    reach[&parent]
                };
                incoming.entry(name).or_default().push((range, roots));
                if let Some(rows) = allowed.get_mut(name) {
                    for alt in rows {
                        if range.contains(&self.preferences[name].versions[alt.version].version) {
                            alt.admitted |= roots;
                        } else if first && !proxies.contains(name) {
                            alt.excluded_first |= roots;
                        }
                    }
                }
            }
        }
        Some(Box::new(Certificate {
            donor: Donor {
                at,
                queries,
                allowed,
                prefetch: prefetch_blockers(r, s, requests, &self.preferences, &incoming)?,
                pins: Vec::new(),
                edges: Vec::new(),
                cost: 0,
                blocked: None,
            },
            nodes,
            local: Vec::new(),
            merged: Vec::new(),
        }))
    }

    #[inline(never)]
    pub(super) fn learn(&mut self, solution: &Resolution<'_>, cert: &mut Option<Box<Certificate>>) {
        let marker = solution
            .env
            .try_universal_markers()
            .unwrap_or(UniversalMarker::TRUE)
            .pep508();
        for (node, version) in &solution.nodes {
            let (id, new) = self
                .preferences
                .entry(node.name.clone())
                .or_default()
                .add(marker, version, false);
            self.epoch += usize::from(new);
            if let Some(c) = cert {
                let support = c.nodes[&(node.name.clone(), node.kind.clone())];
                let pin = Pin {
                    name: node.name.clone(),
                    index: node.index.clone(),
                    version: id,
                    support,
                    check: !self.members.contains_key(&node.name) && node.kind.is_base(),
                };
                if let Some(key) = self.pins.intern(pin) {
                    c.donor.pins.push(key);
                } else {
                    *cert = None;
                }
            }
        }
        if let Some(cert) = cert {
            // A package emits its outgoing edges whenever it is reachable.
            // At the root, use the extra's own support. Duplicate root-to-base
            // edges have the same marker and at least one is common.
            for edge in &solution.edges {
                let node = edge.from.unwrap_or(edge.to);
                let support = self.pins.get(cert.donor.pins[node.0]).support;
                cert.local.push((edge.marker, support));
            }
        }
        self.collect(marker);
    }

    #[inline(never)]
    pub(super) fn save(&mut self, cert: Box<Certificate>) {
        let mut donor = cert.donor;
        let cost = donor.pins.len()
            + donor.queries.len()
            + cert.local.len()
            + donor.allowed.values().map(Vec::len).sum::<usize>();
        if cost > self.budget || cert.merged.len() != cert.local.len() {
            return;
        }
        for (index, (marker, support)) in cert.merged.into_iter().zip(cert.local) {
            let Some(id) = self.edges.intern((index, marker, support)) else {
                return;
            };
            donor.edges.push(id);
        }
        donor.cost = cost;
        self.regions
            .get_mut(&donor.at.0)
            .expect("certified region")
            .donors
            .push(donor);
        self.budget -= cost;
    }

    fn collect(&mut self, marker: MarkerTree) {
        if self
            .regions
            .get(&marker)
            .is_some_and(|region| region.pending.is_empty())
        {
            let region = self.regions.remove(&marker).unwrap();
            self.budget += region.donors.iter().map(|d| d.cost).sum::<usize>();
        }
    }

    #[inline(never)]
    pub(super) fn reuse<I: InstalledPackagesProvider>(
        &mut self,
        r: &ResolverState<I>,
        env: &ResolverEnvironment,
        prefs: &mut Preferences,
        output: &mut ResolutionGraphBuilder<'_>,
    ) -> Option<()> {
        self.start = env.conflict_assignment(&self.bits, &self.sets);
        let (marker, active) = self.start?;
        let region = self.regions.get_mut(&marker)?;
        region.pending.remove(&active);
        let mask = active | COMMON;
        for donor in region.donors.iter_mut().rev() {
            if !can_remove_extras(donor.at.1, active, self.group_mask) {
                continue;
            }
            let removed = donor.at.1 & !active;
            if donor
                .queries
                .iter()
                .any(|(source, read)| mask & source != 0 && removed & read != 0)
            {
                continue;
            }
            let context = Context {
                resolver: r,
                env,
                pins: &self.pins,
                prefs: &self.preferences,
                epoch: self.epoch,
            };
            if donor.blocked_roots(&context, mask) & mask != 0 {
                continue;
            }
            let scope = env.try_universal_markers().unwrap_or(UniversalMarker::TRUE);
            for &id in &donor.pins {
                let pin = self.pins.get(id);
                if pin.support & mask != 0 {
                    let choices = &self.preferences[&pin.name];
                    // This precise version already has a preference from this
                    // PEP 508 region because the donor selected it here.
                    prefs.insert_fork(
                        pin.name.clone(),
                        pin.index.clone(),
                        scope,
                        &choices.versions[pin.version].version,
                    );
                }
            }
            output.extend(
                scope,
                donor.edges.iter().filter_map(|&id| {
                    let (index, marker, support) = *self.edges.get(id);
                    (support & mask != 0).then_some((index, marker))
                }),
            );
            debug!(
                "Reusing solution for {env} after removing {} extras",
                removed.count_ones()
            );
            self.collect(marker);
            return Some(());
        }
        None
    }
}

struct Context<'a, I: InstalledPackagesProvider> {
    resolver: &'a ResolverState<I>,
    env: &'a ResolverEnvironment,
    pins: &'a Table<Pin>,
    prefs: &'a FxHashMap<PackageName, Choices>,
    epoch: usize,
}

impl Donor {
    /// These roots can request a package for which we couldn't prove the
    /// recorded preference is still the first one the resolver would select.
    fn blocked_roots<I: InstalledPackagesProvider>(
        &mut self,
        cx: &Context<'_, I>,
        active: u64,
    ) -> u64 {
        if let Some((_, bits)) = self.blocked.filter(|(epoch, _)| *epoch == cx.epoch) {
            return bits;
        }
        let mut cacheable = true;
        let mut blocked = self.prefetch;
        for &id in &self.pins {
            let pin = cx.pins.get(id);
            if !pin.check {
                continue;
            }
            let choices = &cx.prefs[&pin.name];
            let selected = &choices.versions[pin.version];
            if !selected.scopes.contains(&self.at.0) {
                blocked |= pin.support;
                continue;
            }
            if selected.version.any_prerelease() {
                // Explicit prerelease permissions can depend on conflict flags.
                cacheable = false;
                let permitted = match cx
                    .resolver
                    .selector
                    .prerelease_strategy()
                    .selection(&pin.name, cx.env)
                {
                    PrereleaseSelection::Allow => true,
                    PrereleaseSelection::Disallow => false,
                    PrereleaseSelection::PreferStable => selected
                        .from_lock
                        .iter()
                        .any(|scope| cx.env.included_by_marker(*scope)),
                };
                if !permitted {
                    blocked |= pin.support;
                }
            }
            for (i, pref) in choices.versions.iter().enumerate() {
                if i == pin.version {
                    continue;
                }
                match pref.version.cmp(&selected.version) {
                    Ordering::Less => {}
                    Ordering::Greater => {
                        let alt = self
                            .allowed
                            .get(&pin.name)
                            .and_then(|rows| rows.iter().find(|alt| alt.version == i));
                        let roots = alt.map_or(pin.support, |alt| alt.admitted);
                        if roots != 0
                            && let Some(alt) = alt
                        {
                            if alt.excluded_first & COMMON != 0 {
                                continue;
                            }
                            // The result can depend on which extras remain active.
                            cacheable &= alt.excluded_first == 0;
                            if alt.excluded_first & active != 0 {
                                continue;
                            }
                        }
                        if roots != 0 && pref.scopes.iter().any(|s| cx.env.included_by_marker(*s)) {
                            blocked |= roots;
                        }
                    }
                    Ordering::Equal => blocked |= pin.support,
                }
            }
        }
        if cacheable {
            self.blocked = Some((cx.epoch, blocked));
        }
        blocked
    }
}

/// Would prefetch under any surviving set of requirements be idempotent?
///
/// Each undecided range is contained in at least one incoming range. It
/// contains their intersection. A version every edge admits is therefore a
/// stopping point for descending selection. Use the initial preference order
/// since prefetch runs outside the fork, without its learned preferences.
fn prefetch_blockers<I: InstalledPackagesProvider>(
    r: &ResolverState<I>,
    s: &ForkState<'_>,
    requests: &MetadataRequests,
    choices: &FxHashMap<PackageName, Choices>,
    incoming: &FxHashMap<&PackageName, Vec<(&Range<Version>, u64)>>,
) -> Option<u64> {
    let mut budget = 65_536_usize;
    let mut blocked = 0;
    for (&name, rows) in incoming {
        let response = requests.request_package(name, None).ok()?.wait();
        let VersionsResponse::Found(maps) = &*response else {
            return None;
        };
        let [map] = maps.as_slice() else {
            return None;
        };
        // A preference can select a local variant of its public version.
        // Exclude roots whose requirements might admit any such variant.
        if map.local() {
            for v in map.versions() {
                budget = budget.checked_sub(1)?;
                if v.is_local() {
                    budget = budget.checked_sub(rows.len())?;
                    for &(range, roots) in rows {
                        if range.contains(v) {
                            blocked |= roots;
                        }
                    }
                }
            }
        }
        // Allow is unconditional. The other settings both try stable first.
        let allow = matches!(
            r.selector.prerelease_strategy().selection(name, &s.env),
            PrereleaseSelection::Allow
        );
        let mut visit = |version: &Version, entry: VersionMapDistHandle<'_>| -> Option<bool> {
            budget = budget.checked_sub(rows.len())?;
            let mut every = true;
            let mut roots = 0;
            for &(range, mask) in rows {
                if range.contains(version) {
                    roots |= mask;
                } else {
                    every = false;
                }
            }
            if roots == 0 {
                return Some(false);
            }
            let Ok(cached) = entry.cached_for_prefetch() else {
                blocked |= roots;
                return Some(false);
            };
            let Some(dist) = cached else {
                return Some(false);
            };
            let CandidateDist::Compatible(dist) = CandidateDist::from(dist) else {
                return Some(false);
            };
            let fits = dist
                .requires_python()
                .is_none_or(|requires| s.python_requirement.target().is_contained_by(requires));
            if fits
                && r.index
                    .distributions()
                    .get_registered(dist.for_resolution().distribution_id())
                    .is_none()
            {
                blocked |= roots;
            }
            Some(every)
        };
        let mut pinned = false;
        if let Some(prefs) = choices.get(name) {
            'prefs: for &i in &prefs.prefetch {
                let v = &prefs.versions[i].version;
                for (_, entry) in map.iter(&Range::singleton(v.clone())) {
                    if visit(v, entry)? {
                        pinned = true;
                        break 'prefs;
                    }
                }
            }
        }
        if !pinned {
            let mut completed = false;
            for (version, entry) in map.iter_included(&Range::full()).rev() {
                if (allow || !version.any_prerelease()) && visit(version, entry)? {
                    completed = true;
                    break;
                }
            }
            if !completed {
                for (_, mask) in rows {
                    blocked |= mask;
                }
            }
        }
    }
    Some(blocked)
}

/// Evaluating just one extra predicate is enough to ignore aliases belonging
/// to a different extra. Conservatively include other recursive requirements.
fn may_activate(marker: MarkerTree, active: Option<&ExtraName>) -> bool {
    match marker.kind() {
        MarkerTreeKind::Extra(node)
            if node
                .children()
                .all(|(_, child)| child.is_true() || child.is_false()) =>
        {
            marker.evaluate_only_extras(active.map_or(&[][..], std::slice::from_ref))
        }
        _ => !marker.is_false(),
    }
}

/// Only extras may be dropped. We attribute group dependencies to COMMON
/// because the donor and recipient have identical group assignments.
fn can_remove_extras(donor: u64, recipient: u64, groups: u64) -> bool {
    recipient & !donor == 0 && (donor ^ recipient) & groups == 0
}
