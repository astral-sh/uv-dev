//! Reuse the result of an ordinary preference search. A search learns
//! which preferred releases were outside its range. As long as none
//! of those releases enters the range, the winner is still first among
//! the old preferences.
//!
//! For example, a package locked at 1 and 3 may be chosen at 1 on
//! "<2". That choice remains valid on "<=2" or "!=3", even though the
//! latter range is not a subset of the original.

use super::{Candidate, PackageName, Preferences, Range, Version, VersionChoiceKind, VersionMap};
use crate::preferences::Entry;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use uv_pep508::MarkerTree;

const MAX_REGIONS: usize = 256;
const MAX_NAMES: usize = 1024;
const MAX_MARKERS: usize = 1024;
const MAX_BLOCKERS: usize = 8;

#[derive(Default)]
pub(crate) struct Cache(FxHashMap<MarkerTree, Searches>);

impl Cache {
    /// Start recording searches on the second visit to a region.
    pub(crate) fn region(&mut self, marker: MarkerTree) -> Option<&mut Searches> {
        let full = self.0.len() >= MAX_REGIONS;
        match self.0.entry(marker) {
            std::collections::hash_map::Entry::Occupied(entry) => Some(entry.into_mut()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                if !full {
                    entry.insert(Searches::default());
                }
                None
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Searches {
    answers: FxHashMap<PackageName, Answer>,
    // Only skip comparisons the ordinary sorter has already made
    // against this region. In particular, never intersect an untested
    // marker speculatively (those intersections can be recursive).
    compared: FxHashSet<MarkerTree>,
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
    /// Used with one implicit index, no installed distributions or
    /// local versions, and region-independent selection policies.
    /// Eligibility of each old preference then depends on the range
    /// only through membership of that exact version.
    pub(crate) fn select<'a>(
        &mut self,
        name: &'a PackageName,
        range: &Range<Version>,
        map: &'a VersionMap,
        preferences: &'a Preferences,
        search: impl FnOnce() -> Option<Candidate<'a>>,
    ) -> Option<Candidate<'a>> {
        let entries = preferences.get(name);
        if entries.is_empty() {
            return search();
        }
        if let Some(answer) = self.answers.get_mut(name)
            && let Some(v) = answer.reuse(entries, range, &self.compared)
            && let Some(file) = map.get(v)
        {
            return Some(Candidate::new(name, v, file, VersionChoiceKind::Preference));
        }

        let candidate = search()?;
        if matches!(candidate.choice_kind(), VersionChoiceKind::Preference) {
            self.learn(name, entries, range, candidate.version());
        }
        Some(candidate)
    }

    #[inline(never)]
    fn learn(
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
