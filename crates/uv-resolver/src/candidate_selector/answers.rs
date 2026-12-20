//! Reuse the result of an ordinary preference search. A search learns
//! which preferred releases were outside its range. As long as none
//! of those releases enters the range, the winner is still first among
//! the old preferences.
//!
//! For example, a package locked at 1 and 3 may be chosen at 1 on
//! "<2". That choice remains valid on "<=2" or "!=3", even though the
//! latter range is not a subset of the original.

use super::{
    Candidate, CandidateSelector, PackageName, Range, ResolutionStrategy, Version,
    VersionChoiceKind, VersionMap,
};
use crate::preferences::Entry;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use uv_pep508::MarkerTree;

const MAX_REGIONS: usize = 256;
const MAX_NAMES: usize = 1024;
const MAX_MARKERS: usize = 1024;
const MAX_BLOCKERS: usize = 8;

impl CandidateSelector {
    pub(crate) fn preference_cache(&self) -> Option<Box<Cache>> {
        match self.resolution_strategy {
            ResolutionStrategy::LowestDirect(_) => return None,
            ResolutionStrategy::Highest | ResolutionStrategy::Lowest => {}
        }
        if self.recorder.is_some() || self.prerelease_strategy.is_conditional() {
            return None;
        }

        Some(Box::new(Cache(FxHashMap::default())))
    }
}

pub(crate) struct Cache(FxHashMap<MarkerTree, Searches>);

impl Cache {
    /// Start recording searches on the second visit to a region.
    pub(crate) fn region(&mut self, marker: MarkerTree) -> Option<&mut Searches> {
        let full = self.0.len() >= MAX_REGIONS;
        match self.0.entry(marker) {
            std::collections::hash_map::Entry::Occupied(entry) => Some(entry.into_mut()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                if !full {
                    entry.insert(Searches {
                        answers: FxHashMap::default(),
                        compared: FxHashSet::default(),
                        #[cfg(test)]
                        hits: 0,
                    });
                }
                None
            }
        }
    }
}

pub(crate) struct Searches {
    answers: FxHashMap<PackageName, Answer>,
    // The first comparison can recursively intern an intersection.
    // Skipping it can leave the recursion to a later, deeper stack
    // frame. Fall back to the ordinary sorter until it has compared
    // the marker in this region.
    compared: FxHashSet<MarkerTree>,
    #[cfg(test)]
    hits: usize,
}

#[derive(Default)]
struct Answer {
    winner: usize,
    through: usize,
    blocked: SmallVec<[Version; 2]>,
}

impl Answer {
    fn block(&mut self, v: &Version) -> Option<()> {
        if !self
            .blocked
            .iter()
            .any(|w| w == v && w.release().len() == v.release().len())
        {
            if self.blocked.len() >= MAX_BLOCKERS {
                return None;
            }
            self.blocked.push(v.clone());
        }
        Some(())
    }

    fn reuse<'a>(
        &mut self,
        entries: &'a [Entry],
        range: &Range<Version>,
        compared: &FxHashSet<MarkerTree>,
    ) -> Option<&'a Version> {
        let winner = entries[self.winner].pin().version();
        // Preferences are append-only during the solve. An additional
        // preference for the winner can't hurt its ranking. A different
        // release might now be preferred, so add it to the exclusions.
        let new = &entries[self.through..];
        if !new.is_empty() {
            // A singleton was selected without testing its marker.
            if self.through == 1 && !compared.contains(&entries[0].marker().pep508()) {
                return None;
            }
            for entry in new {
                let marker = entry.marker().pep508();
                if !compared.contains(&marker) {
                    return None;
                }
                let v = entry.pin().version();
                if v != winner || v.release().len() != winner.release().len() {
                    self.block(v)?;
                }
                self.through += 1;
            }
        }
        (range.contains(winner) && !self.blocked.iter().any(|v| range.contains(v)))
            .then_some(winner)
    }
}

impl Searches {
    pub(super) fn lookup<'a>(
        &mut self,
        name: &'a PackageName,
        entries: &'a [Entry],
        range: &Range<Version>,
        map: &'a VersionMap,
    ) -> Option<Candidate<'a>> {
        let answer = self.answers.get_mut(name)?;
        let v = answer.reuse(entries, range, &self.compared)?;
        let file = map.get(v)?;
        #[cfg(test)]
        {
            self.hits += 1;
        }
        Some(Candidate::new(name, v, file, VersionChoiceKind::Preference))
    }

    #[inline(never)]
    pub(super) fn learn(
        &mut self,
        name: &PackageName,
        entries: &[Entry],
        range: &Range<Version>,
        winner: &Version,
    ) {
        if self.answers.len() >= MAX_NAMES && !self.answers.contains_key(name) {
            return;
        }

        // With no index filter the sorter compares every entry.
        if entries.len() > 1 {
            let paid = self
                .answers
                .get(name)
                .map(|a| a.through)
                .filter(|&n| n > 1)
                .unwrap_or(0);
            for e in &entries[paid..] {
                if self.compared.len() >= MAX_MARKERS {
                    break;
                }
                self.compared.insert(e.marker().pep508());
            }
        }

        let mut answer = Answer {
            through: entries.len(),
            ..Answer::default()
        };
        let mut index = None;
        for (i, e) in entries.iter().enumerate() {
            let v = e.pin().version();
            if std::ptr::eq(v, winner) {
                index = Some(i);
            }
            if !range.contains(v) && answer.block(v).is_none() {
                return;
            }
        }
        if let Some(i) = index {
            answer.winner = i;
            self.answers.insert(name.clone(), answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use uv_normalize::PackageName;
    use uv_pep440::Version;
    use uv_pep508::MarkerTree;
    use uv_types::EmptyInstalledPackages;

    use crate::candidate_selector::CandidateSelector;
    use crate::flat_index::FlatDistributions;
    use crate::preferences::{PreferenceSource, Preferences};
    use crate::prioritized_distribution::PrioritizedDist;
    use crate::pubgrub::Range;
    use crate::universal_marker::UniversalMarker;
    use crate::{Exclusions, Manifest, Options, ResolverEnvironment};

    #[test]
    fn reuse_across_ranges() {
        let env = ResolverEnvironment::universal(vec![]);
        let selector =
            CandidateSelector::for_resolution(&Options::default(), &Manifest::simple(vec![]), &env);
        let exclusions = Exclusions::default();
        let name: PackageName = "example".parse().unwrap();
        let low = Version::new([1]);
        let high = Version::new([3]);
        let mut preferences = Preferences::default();
        let mut files = BTreeMap::new();
        for pin in [&low, &high] {
            files.insert(pin.clone(), PrioritizedDist::default());
            preferences.insert(
                name.clone(),
                None,
                UniversalMarker::TRUE,
                pin.clone(),
                PreferenceSource::Lock,
            );
        }

        let local: Version = "1+cpu".parse().unwrap();
        for has_local in [false, true] {
            if has_local {
                files.insert(local.clone(), PrioritizedDist::default());
            }
            let maps = [FlatDistributions::from(files.clone()).into()];
            let mut cache = selector.preference_cache().unwrap();
            assert!(cache.region(MarkerTree::TRUE).is_none());
            let searches = cache.region(MarkerTree::TRUE).unwrap();
            let mut check = |range: Range<Version>, expected: &Version, hits| {
                let candidate = selector
                    .select(
                        &name,
                        &range,
                        &maps,
                        &preferences,
                        &EmptyInstalledPackages,
                        &exclusions,
                        None,
                        &env,
                        None,
                        Some(searches),
                    )
                    .unwrap();
                assert_eq!(candidate.version(), expected);
                assert_eq!(searches.hits, hits);
            };

            let start = if has_local {
                Range::singleton(low.clone())
            } else {
                Range::strictly_lower_than(Version::new([2]))
            };
            check(start, &low, 0);

            // Version 3 is still excluded. Reuse 1 unless a local variant
            // makes the ordinary search sensitive to the expanded range.
            let (expected, hits) = if has_local { (&local, 0) } else { (&low, 1) };
            check(Range::singleton(high.clone()).complement(), expected, hits);

            // Version 3 has entered the range. Search again.
            check(Range::full(), &high, hits);
        }
    }
}
