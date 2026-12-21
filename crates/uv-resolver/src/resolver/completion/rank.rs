use super::{
    Assignments, CellSet, Entry, FxHashMap, Marker, PackageName, PreferenceSource, Preferences,
    Range, Regions, Version,
};

struct Bound {
    parent: PackageName,
    range: Range<Version>,
    required: CellSet,
    base: bool,
}

/// Use only constraints that the ordinary solver would already have seen
/// when it makes the first decision for this name.
#[derive(Default)]
pub(super) struct Bounds {
    dependencies: FxHashMap<PackageName, Vec<Bound>>,
    /// Plain dependencies required directly by the local project.
    direct: FxHashMap<PackageName, CellSet>,
    /// Names discovered directly or possibly promoted by a singleton.
    early: FxHashMap<PackageName, CellSet>,
    /// A separate marker or extra could be decided before the base package.
    proxies: FxHashMap<PackageName, CellSet>,
}

fn include(map: &mut FxHashMap<PackageName, CellSet>, name: &PackageName, cells: &CellSet) {
    map.entry(name.clone())
        .and_modify(|area| area.unite(cells))
        .or_insert_with(|| cells.clone());
}

impl Bounds {
    pub(super) fn new(preferences: &Preferences) -> Self {
        let mut dependencies = FxHashMap::default();
        for (name, entries) in preferences.by_name() {
            let Some(first) = entries.first() else {
                continue;
            };
            if entries
                .iter()
                .any(|e| e.pin().version() != first.pin().version())
            {
                dependencies.insert(name.clone(), Vec::new());
            }
        }
        Self {
            dependencies,
            ..Self::default()
        }
    }

    pub(super) fn insert(
        &mut self,
        project: &PackageName,
        section: &super::Section,
        req: &super::Requirement,
        range: &Range<Version>,
        scope: &CellSet,
    ) {
        let ((parent, _), kind) = section;
        let name = &req.name;
        let plain = req.extras.is_empty() && req.marker.is_true();
        if parent == project && plain {
            include(&mut self.direct, name, scope);
        }
        let Some(deps) = self.dependencies.get_mut(name) else {
            return;
        };
        deps.push(Bound {
            parent: parent.clone(),
            range: range.clone(),
            required: scope.clone(),
            base: parent == project || kind.is_base(),
        });
        if !plain {
            include(&mut self.proxies, name, scope);
            return;
        }
        if parent == project || range.is_singleton_constraint() {
            include(&mut self.early, name, scope);
        }
    }

    fn preceding(
        &self,
        bound: &Bound,
        name: &PackageName,
        project: &PackageName,
    ) -> Option<CellSet> {
        if !bound.base {
            return None;
        }
        let mut cells = bound.required.clone();
        if &bound.parent != project {
            // Before the first possible disagreement, every earlier decision
            // agrees with the plan and there has been no conflict. All local
            // project sections have direct-URL priority. Their direct PyPI
            // requirements are therefore discovered before any transitive
            // name. A transitive name with no singleton keeps its later
            // discovery priority (see PubGrubPriorities::insert).
            cells = cells.intersect(self.direct.get(&bound.parent)?);
            if let Some(early) = self.early.get(name) {
                cells = cells.without(early);
            }
        }
        if let Some(proxies) = self.proxies.get(name) {
            cells = cells.without(proxies);
        }
        Some(cells)
    }
}

pub(super) fn viable_entry<'a>(entries: &'a [Entry], v: &Version) -> Option<&'a Entry> {
    let mut best = None;
    for entry in entries.iter().filter(|e| e.pin().version() == v) {
        // PEP 440 equality ignores trailing zeroes. Preserve the release
        // spelling even when we cannot tell which equal pin would win.
        if entry.pin().version().release().len() != v.release().len() {
            return None;
        }
        if best.is_none() || entry.source() == PreferenceSource::Lock {
            best = Some(entry);
        }
    }
    best
}

impl Bounds {
    pub(super) fn compare<'env, 'id>(
        &self,
        regions: &Regions<'id>,
        root: &super::PackageName,
        assignments: &Assignments,
        maxima: &super::maxima::Maxima,
        prefs: &Preferences,
        cells: impl Iterator<Item = &'env super::ResolverEnvironment>,
    ) -> Option<CellSet> {
        let arena = &regions.arena;
        // Match preferences in the solver environment as CandidateSelector
        // does, before restricting to supported marker combinations.
        let mut raw = Vec::with_capacity(cells.size_hint().0);
        let mut published = Vec::with_capacity(cells.size_hint().0);
        for env in cells {
            raw.push(arena.import(env.fork_markers()?));
            published.push(arena.without_extras(env.local_marker(arena)?));
        }
        let mut cache = FxHashMap::default();
        let mut union = |marker: Marker<'id>, set: &mut CellSet| {
            // Each new marker compares against every fork. Limit this table
            // to one word of masks per fork.
            let size = cache.len();
            let mask = match cache.entry(marker) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    if size >= u64::BITS as usize {
                        return None;
                    }
                    e.insert(CellSet::matching(&raw, |&cell| {
                        !arena.is_disjoint(cell, marker)
                    }))
                }
            };
            set.unite(mask);
            Some(())
        };
        let empty = CellSet::matching(&raw, |_| false);
        let mut ambiguous = empty.clone();
        for (name, versions) in assignments {
            if name == root {
                continue;
            }
            let entries = prefs.get(name);
            let Some(first) = entries.first() else {
                continue;
            };
            if entries
                .iter()
                .all(|e| e.pin().version() == first.pin().version())
            {
                continue;
            }
            let mut possible = FxHashMap::default();
            for e in entries {
                let scope = possible
                    .entry(e.pin().version())
                    .or_insert_with(|| empty.clone());
                union(arena.import(e.marker().pep508()), scope)?;
                if possible.len() > u64::BITS as usize {
                    return None;
                }
            }
            for (version, area) in versions {
                // A previously completed fork also contributes preferences.
                // Overestimate by including even forks after this one.
                let scope = possible.get_mut(version)?;
                for (i, &published) in published.iter().enumerate() {
                    if area.contains(i) {
                        union(published, scope)?;
                    }
                }
            }
            for (chosen, area) in versions {
                let entry = viable_entry(entries, chosen)?;
                let mut unmatched = area.clone();
                // To count a match for our choice, require it to hold
                // throughout the cell, including any finer forks. Only
                // count entries whose source we checked for file selection.
                for e in entries
                    .iter()
                    .filter(|e| e.pin().version() == chosen && e.source() == entry.source())
                {
                    let mut counterexamples = empty.clone();
                    union(
                        arena.import(e.marker().pep508()).negate(),
                        &mut counterexamples,
                    )?;
                    unmatched = unmatched.intersect(&counterexamples);
                    if unmatched.empty() {
                        break;
                    }
                }
                for (&other, matching) in &possible {
                    if maxima.excludes(name, other) {
                        continue;
                    }
                    let mut remaining = match other.cmp(chosen) {
                        std::cmp::Ordering::Equal => continue,
                        std::cmp::Ordering::Less => unmatched.intersect(matching),
                        std::cmp::Ordering::Greater => {
                            area.intersect(&unmatched.combine(matching, |a, b| a | b))
                        }
                    };
                    if !remaining.empty() {
                        let mut via_dependency = empty.clone();
                        for bound in self.dependencies.get(name)? {
                            if bound.range.contains(other) {
                                via_dependency.unite(&bound.required);
                            } else if let Some(required) = self.preceding(bound, name, root) {
                                remaining = remaining.without(&required);
                            }
                        }
                        // The first decision for this name must come from
                        // at least one dependency of an earlier decision.
                        remaining = remaining.intersect(&via_dependency);
                    }
                    ambiguous.unite(&remaining);
                }
            }
        }
        Some(ambiguous)
    }
}
#[cfg(test)]
mod tests {
    use super::super::{
        Assignments, CellSet, PackageName, Range, ResolverEnvironment, Version, local,
    };
    use super::Bounds;
    use crate::{Preference, preferences::Preferences};
    use uv_distribution_types::{Requirement, RequirementSource};
    use uv_pypi_types::VerbatimParsedUrl;
    use uv_resolver_types::PackageNodeKind;

    #[test]
    fn competing_unmarked_preferences() {
        let env = ResolverEnvironment::universal(vec![]);
        let project: PackageName = "project".parse().unwrap();
        let name: PackageName = "color".parse().unwrap();
        let chosen = Version::new([1]);
        let prefs = Preferences::from_iter(
            [1, 2].map(|n| Preference::from_locked(name.clone(), Version::new([n]), None, vec![])),
            &env,
        );
        let scope = CellSet(Box::new([1]));
        let mut plan = Assignments::default();
        plan.entry(name.clone())
            .or_default()
            .insert(chosen, scope.clone());
        local::scope(|arena| {
            let all = arena.import(uv_pep508::MarkerTree::TRUE);
            let regions = super::super::Regions {
                arena,
                cells: vec![all],
                unsplit: vec![all],
                python: super::FxHashMap::default(),
                all: scope.clone(),
                memo: super::FxHashMap::default(),
                active: super::FxHashMap::default(),
            };
            let mut bounds = Bounds::new(&prefs);
            let unique = |bounds: &Bounds| {
                bounds
                    .compare(
                        &regions,
                        &project,
                        &plan,
                        &super::super::maxima::Maxima::default(),
                        &prefs,
                        std::iter::once(&env),
                    )
                    .unwrap()
                    .empty()
            };
            let add = |bounds: &mut Bounds, parent: &PackageName, requirement: &str| {
                let req = Requirement::from(
                    requirement
                        .parse::<uv_pep508::Requirement<VerbatimParsedUrl>>()
                        .unwrap(),
                );
                let RequirementSource::Registry { specifier, .. } = &req.source else {
                    panic!("expected a registry requirement")
                };
                let section = ((parent.clone(), Version::new([1])), PackageNodeKind::Base);
                bounds.insert(
                    &project,
                    &section,
                    &req,
                    &Range::from(specifier.clone()),
                    &scope,
                );
            };

            let helper = "helper".parse().unwrap();
            let other = "peer".parse().unwrap();

            add(&mut bounds, &helper, "color<2");
            assert!(unique(&bounds));
            add(&mut bounds, &other, "color");
            assert!(!unique(&bounds));

            // The project introduces the helper before any purely transitive name.
            add(&mut bounds, &project, "helper");
            assert!(unique(&bounds));

            // A singleton can give color priority before the helper is decided.
            add(&mut bounds, &other, "color==1");
            assert!(!unique(&bounds));

            add(&mut bounds, &project, "color<2");
            assert!(unique(&bounds));
            add(&mut bounds, &helper, "color[extra]");
            assert!(!unique(&bounds));
        });
    }
    #[test]
    fn equal_versions_with_different_spelling() {
        let env = ResolverEnvironment::universal(vec![]);
        let name: PackageName = "color".parse().unwrap();
        let prefs = Preferences::from_iter(
            [Preference::from_locked(
                name.clone(),
                Version::new([2, 0]),
                None,
                vec![],
            )],
            &env,
        );
        let pins = prefs.get(&name);
        assert!(super::viable_entry(pins, &Version::new([2, 0])).is_some());
        assert!(super::viable_entry(pins, &Version::new([2])).is_none());
    }
}
