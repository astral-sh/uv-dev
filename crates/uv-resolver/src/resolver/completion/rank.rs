use super::{
    Assignments, CellSet, Entry, FxHashMap, Marker, PreferenceSource, Preferences, Range, Regions,
    Release, Section, Version,
};

struct Need {
    node: usize,
    scope: CellSet,
    range: Range<Version>,
}

struct Facet {
    release: Release,
    children: Vec<Need>,
    reached: CellSet,
    sent: CellSet,
}

#[derive(Default)]
struct Choice {
    facets: Vec<usize>,
    rivals: Vec<(Version, CellSet)>,
}

/// Verify that higher preferences have been excluded everywhere they might
/// win. A constraint can justify a choice only in forks where that constraint
/// is needed throughout the fork and its parent was already justified.
/// Ambiguous or mutually dependent choices stay with the ordinary solver.
pub(super) struct Ranking {
    empty: CellSet,
    contested: FxHashMap<Release, Choice>,
    sections: FxHashMap<Section, usize>,
    facets: Vec<Facet>,
    todo: Vec<usize>,
}

impl Ranking {
    pub(super) fn new(regions: &Regions<'_>) -> Self {
        Self {
            empty: CellSet::matching(&regions.cells, |_| false),
            contested: FxHashMap::default(),
            sections: FxHashMap::default(),
            facets: Vec::new(),
            todo: Vec::new(),
        }
    }

    pub(super) fn index(&mut self, section: &Section) -> usize {
        *self.sections.entry(section.clone()).or_insert_with(|| {
            let id = self.facets.len();
            self.facets.push(Facet {
                release: section.0.clone(),
                children: Vec::new(),
                reached: self.empty.clone(),
                sent: self.empty.clone(),
            });
            id
        })
    }

    pub(super) fn root(&mut self, section: &Section, scope: &CellSet) {
        // An extra inactive throughout this batch needs no output node.
        if scope.empty() {
            return;
        }
        let id = self.index(section);
        self.facets[id].reached.unite(scope);
        self.todo.push(id);
    }

    pub(super) fn constrained<'id>(
        &mut self,
        regions: &mut Regions<'id>,
        parent: &Section,
        target: &Section,
        cells: &CellSet,
        guard: Marker<'id>,
        range: &Range<Version>,
    ) {
        let scope = cells.without(regions.touches(guard.negate()));
        if scope.empty() {
            return;
        }
        let node = self.index(target);
        let source = self.index(parent);
        self.facets[source].children.push(Need {
            node,
            scope,
            range: range.clone(),
        });
    }

    pub(super) fn verify(mut self) -> Option<(CellSet, FxHashMap<Section, usize>)> {
        if self.contested.is_empty() {
            return Some((self.empty, self.sections));
        }
        let mut budget = 100_000usize;
        while let Some(id) = self.todo.pop() {
            budget = budget.checked_sub(1)?;
            let facet = &mut self.facets[id];
            let mut ready = facet.reached.without(&facet.sent);
            if let Some(choice) = self.contested.get(&facet.release) {
                budget = budget.checked_sub(choice.rivals.len())?;
                for (_, blocked) in &choice.rivals {
                    ready = ready.without(blocked);
                }
            }
            if ready.empty() {
                continue;
            }
            facet.sent.unite(&ready);
            let edges = std::mem::take(&mut facet.children);
            budget = budget.checked_sub(edges.len())?;
            for Need { node, scope, range } in &edges {
                let active = scope.intersect(&ready);
                if active.empty() {
                    continue;
                }
                let target = &mut self.facets[*node];
                target.reached.unite(&active);
                self.todo.push(*node);

                if let Some(choice) = self.contested.get_mut(&target.release) {
                    let mut changed = false;
                    budget = budget.checked_sub(choice.rivals.len())?;
                    for (rival, blocked) in &mut choice.rivals {
                        if !range.contains(rival) && blocked.overlaps(&active) {
                            *blocked = blocked.without(&active);
                            changed = true;
                        }
                    }
                    if changed {
                        self.todo.extend(&choice.facets);
                    }
                }
            }
            self.facets[id].children = edges;
        }

        let mut unproved = self.empty;
        for choice in self.contested.into_values() {
            for (_, blocked) in choice.rivals {
                unproved.unite(&blocked);
            }
        }
        Some((unproved, self.sections))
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

impl Ranking {
    pub(super) fn compare<'env, 'id>(
        &mut self,
        regions: &Regions<'id>,
        root: &super::PackageName,
        assignments: &Assignments,
        prefs: &Preferences,
        cells: impl Iterator<Item = &'env super::ResolverEnvironment>,
    ) -> Option<()> {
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
                    let remaining = match other.cmp(chosen) {
                        std::cmp::Ordering::Equal => continue,
                        std::cmp::Ordering::Less => unmatched.intersect(matching),
                        std::cmp::Ordering::Greater => {
                            area.intersect(&unmatched.combine(matching, |a, b| a | b))
                        }
                    };
                    if !remaining.empty() {
                        self.contested
                            .entry((name.clone(), chosen.clone()))
                            .or_default()
                            .rivals
                            .push((other.clone(), remaining));
                    }
                }
            }
        }
        for (id, facet) in self.facets.iter().enumerate() {
            if let Some(choice) = self.contested.get_mut(&facet.release) {
                choice.facets.push(id);
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Assignments, CellSet, PackageName, PackageNodeKind, Range, ResolverEnvironment, Version,
        local,
    };
    use super::Ranking;
    use crate::{Preference, preferences::Preferences};

    #[test]
    fn competing_unmarked_preferences() {
        let env = ResolverEnvironment::universal(vec![]);
        let node = |name: &str| {
            (
                (name.parse::<PackageName>().unwrap(), Version::new([1])),
                PackageNodeKind::Base,
            )
        };
        let root = node("project");
        let ((project, _), _) = &root;
        let release = node("color");
        let ((name, chosen), _) = &release;
        let helper = node("helper");
        let prefs = Preferences::from_iter(
            [1, 2].map(|n| Preference::from_locked(name.clone(), Version::new([n]), None, vec![])),
            &env,
        );
        let scope = CellSet(Box::new([1]));
        let mut plan = Assignments::default();
        plan.entry(name.clone())
            .or_default()
            .insert(chosen.clone(), scope.clone());
        for (independent, conditional) in [(false, false), (true, false), (true, true)] {
            local::scope(|arena| {
                let all = arena.import(uv_pep508::MarkerTree::TRUE);
                let last = if conditional {
                    arena.extra("optional".parse().unwrap())
                } else {
                    all
                };
                let mut regions = super::super::Regions {
                    arena,
                    cells: vec![all],
                    all: scope.clone(),
                    memo: super::FxHashMap::default(),
                    active: super::FxHashMap::default(),
                };
                let mut order = Ranking::new(&regions);
                let inactive = node("inactive");
                order.root(&inactive, &CellSet(Box::new([0])));
                let either = Range::from(">=1".parse::<uv_pep440::VersionSpecifiers>().unwrap());
                let pin = Range::singleton(chosen.clone());
                order.root(&root, &scope);
                let mut edge = |a, b, r| order.constrained(&mut regions, a, b, &scope, all, r);
                edge(&root, &release, &either);
                edge(&release, &helper, &either);

                // Version 1 wins only if the project needs the helper
                // independently. A cycle through the helper cannot
                // override the higher preference for version 2.
                if independent {
                    edge(&root, &helper, &either);
                }
                order.constrained(&mut regions, &helper, &release, &scope, last, &pin);
                order
                    .compare(&regions, project, &plan, &prefs, std::iter::once(&env))
                    .unwrap();
                // A conditional pin still leaves version 2 viable outside its marker.
                let (unproved, indices) = order.verify().unwrap();
                assert!(!indices.contains_key(&inactive));
                assert_eq!(unproved.empty(), independent && !conditional);
            });
        }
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
