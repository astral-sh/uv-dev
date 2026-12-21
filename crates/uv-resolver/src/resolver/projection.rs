//! Project a solved initial fork onto a smaller set of root extras.
//! PubGrub tracks which root requirements reach each package. uv checks
//! whether dropping extras only removes dependencies within this region.
use super::{
    ConflictItem, ForkState, FxHashMap, FxHashSet, Id, InstalledPackagesProvider, MarkerTree,
    MetadataResponse, PackageName, PackageNodeKind, PendingFork, Preferences, PreviewFeature,
    PubGrubPackage, PubGrubPackageInner, Range, Resolution, ResolutionGraphBuilder, ResolutionMode,
    ResolverEnvironment, ResolverState, UniversalMarker, Version, VersionsResponse, debug,
};
use petgraph::graph::EdgeIndex;
use uv_normalize::ExtraName;
use uv_pep508::MarkerTreeKind;

const COMMON: u64 = 1 << 63;
const MAX_GRAPH_ITEMS: usize = 1_500_000;

type Assignment = (MarkerTree, u64);
type GraphEdge = (EdgeIndex, MarkerTree, u64);

pub(super) struct Projections {
    project: PackageName,
    bits: FxHashMap<ConflictItem, u64>,
    sets: Vec<u64>,
    extras: FxHashMap<ExtraName, u64>,
    group_mask: u64,
    regions: FxHashMap<MarkerTree, Region>,
    budget: usize,
    start: Option<Assignment>,
}

#[derive(Default)]
struct Region {
    pending: FxHashSet<u64>,
    donors: Vec<Donor>,
}

struct Donor {
    at: Assignment,
    queries: FxHashMap<u64, u64>,
    edges: Vec<GraphEdge>,
    cost: usize,
    pins: Vec<Pin>,
}

struct Pin {
    name: PackageName,
    version: Version,
    support: u64,
    early: Vec<(u64, Range<Version>)>,
}

/// Map solver IDs to the output graph before rewinding the fork's arena.
pub(super) struct Certificate {
    donor: Donor,
    nodes: FxHashMap<(PackageName, PackageNodeKind), u64>,
    local: Vec<(MarkerTree, u64)>,
    pub(super) merged: Vec<EdgeIndex>,
}

impl Certificate {
    pub(super) fn bind(&mut self, solution: &Resolution<'_>) {
        // A reachable package contributes all its outgoing edges. At the
        // root use the target extra's own support.
        for edge in &solution.edges {
            let node = edge.from.unwrap_or(edge.to);
            let package = &solution.nodes[node.0].0;
            let support = self.nodes[&(package.name.clone(), package.kind.clone())];
            self.local.push((edge.marker, support));
        }
    }
}

impl Projections {
    #[inline(never)]
    pub(super) fn new<I: InstalledPackagesProvider>(
        resolver: &ResolverState<I>,
        initial: &[PendingFork<'_>],
    ) -> Option<Box<Self>> {
        let r = resolver;
        if initial.len() < 2
            || r.conflicts.is_empty()
            || r.workspace_members.len() != 1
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
        let project = r.workspace_members.first()?;
        // The solved edges already include constraints and overrides. Allow
        // registry bounds on other names that apply in the same marker region
        // regardless of which conflicting extras are enabled.
        let modifiers = r
            .constraints
            .requirements()
            .chain(r.modifiers.global_overrides())
            .chain(r.modifiers.scoped_overrides());
        for req in modifiers {
            if req.name == *project
                || !req.extras.is_empty()
                || !req.groups.is_empty()
                || !matches!(
                    req.source,
                    uv_distribution_types::RequirementSource::Registry { index: None, .. }
                )
                || req.marker.without_extras() != req.marker
            {
                return None;
            }
        }
        if !r.urls.single_member(project)
            || r.requirements
                .iter()
                .any(|req| req.name != *project || req.marker != MarkerTree::TRUE)
        {
            return None;
        }
        let mut bits = FxHashMap::default();
        let mut extras = FxHashMap::default();
        let mut group_mask = 0;
        for item in r
            .conflicts
            .iter()
            .flat_map(uv_pypi_types::ConflictSet::iter)
        {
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
        Some(Box::new(Self {
            project: project.clone(),
            bits,
            sets,
            extras,
            group_mask,
            regions,
            budget: MAX_GRAPH_ITEMS,
            start: None,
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
        solution: &FxHashMap<Id<PubGrubPackage>, Version>,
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
        let mut present = 0;
        let mut remaining = MAX_GRAPH_ITEMS;
        for (&id, version) in solution {
            let PubGrubPackageInner::Package { name, kind, marker } = &*s.pubgrub.package_store[id]
            else {
                continue;
            };
            if !marker.is_true() {
                if name == &self.project {
                    return None;
                }
                continue;
            }
            if kind.group().is_some() && name != &self.project {
                return None;
            }
            if name != &self.project && !kind.is_base() {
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
                if deps
                    .iter()
                    .any(|d| d.name == self.project || !d.groups.is_empty() || !d.marker.is_true())
                {
                    return None;
                }
                deps
            } else {
                archive.metadata.requires_dist.as_ref()
            };
            // This rules out even an inactive non-registry requirement.
            if deps.iter().any(|d| {
                !matches!(
                    d.source,
                    uv_distribution_types::RequirementSource::Registry { index: None, .. }
                )
            }) {
                return None;
            }

            if name != &self.project {
                // Prerelease permission can depend on which extra is active.
                if version.any_prerelease()
                    || s.source(name, version).0.is_some()
                    || deps.iter().any(|d| d.name == self.project)
                    || !r.installed_packages.get_packages(name).is_empty()
                {
                    return None;
                }
                // A wider range can select a local variant even when the public
                // version is still the first preference. Restrict reuse to a
                // single index without local versions.
                let versions = r.index.implicit().get(name)?;
                let VersionsResponse::Found(maps) = &*versions else {
                    return None;
                };
                let [map] = maps.as_slice() else {
                    return None;
                };
                if map.local() {
                    return None;
                }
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
        let mut common = false;
        let graph = s.pubgrub.solved_graph(solution, |child| {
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
                } if name == &self.project && kind.is_base() => COMMON,
                _ => return None,
            };
            common |= seed == COMMON;
            Some(seed)
        })?;
        if !common {
            return None;
        }
        let mut nodes = FxHashMap::default();
        // The directory project and its extras have priority over registry
        // packages. Their dependencies constrain the first registry choice,
        // unless that choice could occur via a separate proxy package.
        let mut direct = FxHashMap::<_, Vec<_>>::default();
        let mut proxies = FxHashSet::default();
        if s.fork_urls.contains_key(&self.project)
            && !r.requirements.is_empty()
            && r.requirements.iter().all(|req| {
                matches!(
                    req.source,
                    uv_distribution_types::RequirementSource::Directory { .. }
                )
            })
        {
            for &id in solution.keys() {
                let package = &s.pubgrub.package_store[id];
                if package.name_no_root() == Some(&self.project) {
                    for (child, range) in graph.requirements(id) {
                        if let Some(name) = s.pubgrub.package_store[child].name_no_root() {
                            direct
                                .entry(name)
                                .or_default()
                                .push((graph.support(id)?, range.clone()));
                        }
                    }
                } else if !matches!(&**package, PubGrubPackageInner::Package { kind, marker, .. } if kind.is_base() && marker.is_true())
                    && let Some(name) = package.name_no_root()
                {
                    proxies.insert(name);
                }
            }
            direct.retain(|name, _| !proxies.contains(name));
        }
        let mut pins = Vec::new();
        for (&id, version) in solution {
            let PubGrubPackageInner::Package {
                name,
                kind,
                marker: MarkerTree::TRUE,
            } = &*s.pubgrub.package_store[id]
            else {
                continue;
            };
            let support = graph.support(id)?;
            let support = if support & COMMON != 0 {
                COMMON
            } else {
                support
            };
            nodes.insert((name.clone(), kind.clone()), support);
            if name == &self.project {
                // Also rules out indirect activation of a conflicting root.
                if support != self.supplier(kind.extra()) {
                    return None;
                }
            } else if kind.is_base() {
                pins.push(Pin {
                    name: name.clone(),
                    version: version.clone(),
                    support,
                    early: direct.remove(name).unwrap_or_default(),
                });
            }
        }
        Some(Box::new(Certificate {
            donor: Donor {
                at,
                queries,
                edges: Vec::new(),
                cost: 0,
                pins,
            },
            nodes,
            local: Vec::new(),
            merged: Vec::new(),
        }))
    }

    pub(super) fn save(&mut self, cert: Certificate) {
        let mut donor = cert.donor;
        donor.cost = donor.queries.len()
            + cert.local.len()
            + donor.pins.iter().map(|p| 1 + p.early.len()).sum::<usize>();
        if donor.cost > self.budget || cert.merged.len() != cert.local.len() {
            return;
        }
        donor.edges = cert
            .merged
            .into_iter()
            .zip(cert.local)
            .map(|(id, (marker, support))| (id, marker, support))
            .collect();
        self.budget -= donor.cost;
        self.regions
            .get_mut(&donor.at.0)
            .expect("certified region")
            .donors
            .push(donor);
    }

    #[inline(never)]
    pub(super) fn reuse(
        &mut self,
        env: &ResolverEnvironment,
        prefs: &Preferences,
        output: &mut ResolutionGraphBuilder<'_>,
    ) -> Option<()> {
        self.start = env.conflict_assignment(&self.bits, &self.sets);
        let (marker, active) = self.start?;
        let region = self.regions.get_mut(&marker)?;
        region.pending.remove(&active);
        let mask = active | COMMON;
        let donor = region.donors.iter().rev().find(|donor| {
            if !can_remove_extras(donor.at.1, active, self.group_mask) {
                return false;
            }
            let removed = donor.at.1 & !active;
            if donor
                .queries
                .iter()
                .any(|(source, read)| mask & source != 0 && removed & read != 0)
            {
                return false;
            }
            donor.pins.iter().all(|pin| pin.preferred(env, prefs, mask))
        });
        if let Some(donor) = donor {
            // The donor already added every retained pin to preferences for
            // this PEP 508 region. Conflict flags do not affect pin ranking.
            let scope = env.try_universal_markers().unwrap_or(UniversalMarker::TRUE);
            output.extend(
                scope,
                donor.edges.iter().filter_map(|&(id, marker, support)| {
                    (support & mask != 0).then_some((id, marker))
                }),
            );
            debug!(
                "Reusing solution for {env} after removing {} extras",
                (donor.at.1 & !active).count_ones()
            );
        }
        let reused = donor.map(|_| ());
        if region.pending.is_empty() {
            self.budget += region.donors.iter().map(|d| d.cost).sum::<usize>();
            self.regions.remove(&marker);
        }
        reused
    }
}

impl Pin {
    /// The donor already registered this stable version in the same marker
    /// region. Require it to lead even before learning transitive bounds.
    fn preferred(&self, env: &ResolverEnvironment, prefs: &Preferences, mask: u64) -> bool {
        if self.support & mask == 0 {
            return true;
        }
        let Some(entries) = prefs.get(&self.name) else {
            return false;
        };
        let range = self
            .early
            .iter()
            .filter(|(roots, _)| roots & mask != 0)
            .fold(Range::full(), |range, (_, bound)| range.intersection(bound));
        entries
            .ranked(&range, None, env, || true)
            .next()
            .is_some_and(|(v, _)| {
                v == &self.version && v.release().len() == self.version.release().len()
            })
    }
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
