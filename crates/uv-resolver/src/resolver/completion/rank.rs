use super::{
    Assignments, CellSet, Entry, FxHashMap, Marker, PackageName, PreferenceSource, Preferences,
    Range, Regions, Version,
};

/// Requirements of the local project that apply throughout a cell.
/// A dependency of a preferred registry release cannot eliminate a rival.
#[derive(Default)]
pub(super) struct RootBounds(FxHashMap<PackageName, Vec<(Range<Version>, CellSet)>>);

impl RootBounds {
    pub(super) fn insert(&mut self, name: PackageName, range: Range<Version>, cells: CellSet) {
        if !cells.empty() {
            self.0.entry(name).or_default().push((range, cells));
        }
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

impl RootBounds {
    pub(super) fn compare<'env, 'id>(
        &self,
        regions: &Regions<'id>,
        root: &super::PackageName,
        assignments: &Assignments,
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
            set.unite(cache.entry(marker).or_insert_with(|| {
                CellSet::matching(&raw, |&cell| !arena.is_disjoint(cell, marker))
            }));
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
                union(arena.import(e.marker().pep508()), scope);
            }
            for (version, area) in versions {
                // A previously completed fork also contributes preferences.
                // Overestimate by including even forks after this one.
                let scope = possible.get_mut(version)?;
                for (i, &published) in published.iter().enumerate() {
                    if area.contains(i) {
                        union(published, scope);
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
                    );
                    unmatched = unmatched.intersect(&counterexamples);
                    if unmatched.empty() {
                        break;
                    }
                }
                for (&other, matching) in &possible {
                    let mut remaining = match other.cmp(chosen) {
                        std::cmp::Ordering::Equal => continue,
                        std::cmp::Ordering::Less => unmatched.intersect(matching),
                        std::cmp::Ordering::Greater => {
                            area.intersect(&unmatched.combine(matching, |a, b| a | b))
                        }
                    };
                    if let Some(constraints) = self.0.get(name) {
                        for (range, required) in constraints {
                            if remaining.empty() {
                                break;
                            }
                            if !range.contains(other) {
                                remaining = remaining.without(required);
                            }
                        }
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
    use super::RootBounds;
    use crate::{Preference, preferences::Preferences};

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
            let mut bounds = RootBounds::default();
            let unique = |bounds: &RootBounds| {
                bounds
                    .compare(&regions, &project, &plan, &prefs, std::iter::once(&env))
                    .unwrap()
                    .empty()
            };
            assert!(!unique(&bounds));
            let pin = Range::from("==1".parse::<uv_pep440::VersionSpecifiers>().unwrap());
            // A pin outside this environment cannot eliminate version 2.
            bounds.insert(name.clone(), pin.clone(), CellSet(Box::new([0])));
            assert!(!unique(&bounds));
            bounds.insert(name, pin, scope.clone());
            assert!(unique(&bounds));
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
