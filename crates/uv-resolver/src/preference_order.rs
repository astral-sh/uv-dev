//! Reuse stable preference sort orders across packages and resolver forks.
//!
//! Two packages can each prefer their first pin, then their second, then
//! their first again. Each history can be labeled 0, 1, 0 even if the
//! packages have different versions and markers. If both sorts make the
//! same comparisons, they return the same permutation of input positions.
//!
//! On a hit we check the first comparison of each directed pair of labels
//! in the order the sort made them. If a result changes, we learn a new
//! permutation. Computing new marker answers in first-use order preserves
//! the order of operations on the marker interner.

use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use rustc_hash::FxHashMap;

use uv_normalize::PackageName;
use uv_pep508::MarkerTree;

use crate::ResolverEnvironment;
use crate::preferences::Entry;

/// Cache long preference lists with recurring sort keys.
pub(super) const MIN_ENTRIES: usize = 32;
const MAX_ENTRIES: usize = 16_384;
// Each label gets a bit in a row of the comparison table.
const MAX_KEYS: u32 = u32::BITS;
const MAX_PACKAGES: usize = 4096;
const MAX_LABELS: usize = 1 << 20;
const MAX_PREFIXES: usize = 1 << 18;
const MAX_ORDER_INDICES: usize = 1 << 20;
const MAX_ANSWERS: usize = 1 << 18;
const MAX_ORDERS: usize = 512;

/// Associated with one append-only preferences map. A clone starts fresh.
#[derive(Default)]
pub(super) struct OrderCache(OnceLock<Box<Mutex<Orders>>>);

impl Clone for OrderCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl OrderCache {
    #[inline(never)]
    pub(super) fn order<'a, K: Ord + Copy>(
        &self,
        name: &PackageName,
        entries: &'a [Entry],
        env: &ResolverEnvironment,
        key: impl Fn(&'a Entry, bool) -> K,
    ) -> Option<Arc<[u16]>> {
        if !(MIN_ENTRIES..=MAX_ENTRIES).contains(&entries.len()) {
            return None;
        }
        let mut orders = self.0.get_or_init(Box::default).try_lock().ok()?;
        if orders.answers.len() >= MAX_ANSWERS {
            orders.answers.clear();
        }
        let fork = env.fork_markers();
        loop {
            // A recursive marker operation must have as much stack as it
            // would have in the ordinary sort. Return from validation and
            // sorting before calculating a missing answer.
            match orders.predict(name, entries, fork, &key)? {
                Next::Ready(indices) => return Some(indices),
                Next::Missing(marker) => {
                    let included = env.included_by_marker(marker);
                    orders.answers.insert((fork, marker), included);
                }
            }
        }
    }
}

/// Labels are integers assigned to distinct sort operands in order of first
/// occurrence. Equal labels imply identical inputs to the key function.
#[derive(Default)]
struct History {
    prefix: u32,
    labels: Vec<u8>,
    representatives: Vec<u16>,
}

#[derive(Default)]
struct Prefixes {
    children: FxHashMap<(u32, u8), u32>,
    labels: usize,
}

impl History {
    fn extend(&mut self, prefixes: &mut Prefixes, entries: &[Entry]) -> Option<()> {
        for entry in &entries[self.labels.len()..] {
            if prefixes.labels >= MAX_LABELS {
                return None;
            }
            let matches = |&i: &u16| {
                let rep = &entries[usize::from(i)];
                rep.marker().pep508() == entry.marker().pep508()
                    && rep
                        .pin()
                        .version()
                        .same_representation(entry.pin().version())
            };
            let label = u8::try_from(
                self.representatives
                    .iter()
                    .position(matches)
                    .unwrap_or(self.representatives.len()),
            )
            .ok()?;
            if u32::from(label) >= MAX_KEYS {
                return None;
            }
            let edge = (self.prefix, label);
            self.prefix = if prefixes.children.len() < MAX_PREFIXES {
                let next = u32::try_from(prefixes.children.len() + 1).ok()?;
                *prefixes.children.entry(edge).or_insert(next)
            } else {
                *prefixes.children.get(&edge)?
            };
            if usize::from(label) == self.representatives.len() {
                self.representatives
                    .push(u16::try_from(self.labels.len()).ok()?);
            }
            self.labels.push(label);
            prefixes.labels += 1;
        }
        Some(())
    }
}

struct Comparison {
    left: u8,
    right: u8,
    result: Ordering,
}

struct Permutation {
    checks: Box<[Comparison]>,
    indices: Arc<[u16]>,
}

impl Permutation {
    #[inline(never)]
    fn learn(history: &History, mut compare: impl FnMut(u8, u8) -> Ordering) -> Self {
        let mut checks = Vec::new();
        let mut seen = vec![0u32; history.representatives.len()];
        let mut indices: Vec<usize> = (0..history.labels.len()).collect();
        indices.sort_by(|&a, &b| {
            let left = history.labels[a];
            let right = history.labels[b];
            let result = compare(left, right);
            let row = &mut seen[usize::from(left)];
            let bit = 1 << right;
            if *row & bit == 0 {
                *row |= bit;
                checks.push(Comparison {
                    left,
                    right,
                    result,
                });
            }
            result
        });
        Self {
            checks: checks.into_boxed_slice(),
            indices: indices
                .into_iter()
                .map(|i| u16::try_from(i).expect("bounded history"))
                .collect(),
        }
    }
}

enum Next {
    Ready(Arc<[u16]>),
    Missing(MarkerTree),
}

/// The trie assigns identical IDs to identical sequences of labels. Package
/// histories and prefix nodes stop growing at a limit. Orders use FIFO eviction.
#[derive(Default)]
struct Orders {
    packages: FxHashMap<PackageName, Option<Box<History>>>,
    prefixes: Prefixes,
    permutations: FxHashMap<u32, Permutation>,
    oldest: VecDeque<u32>,
    indices: usize,
    answers: FxHashMap<(Option<MarkerTree>, MarkerTree), bool>,
}

impl Orders {
    #[inline(never)]
    fn predict<'a, K: Ord + Copy>(
        &mut self,
        name: &PackageName,
        entries: &'a [Entry],
        fork: Option<MarkerTree>,
        key: &impl Fn(&'a Entry, bool) -> K,
    ) -> Option<Next> {
        let room = self.packages.len() < MAX_PACKAGES;
        let slot = match self.packages.get_mut(name) {
            Some(slot) => slot,
            None if room => self
                .packages
                .entry(name.clone())
                .or_insert_with(|| Some(Box::default())),
            None => return None,
        };
        let history = slot.as_mut()?;
        if history.extend(&mut self.prefixes, entries).is_none() {
            *slot = None;
            return None;
        }
        let id = history.prefix;
        // Treat an unknown marker as excluded until we can ask the
        // environment. Such a sort is only a prediction. Earlier results
        // determine which positions the sort compares next. Its *first*
        // missing marker is therefore the one the ordinary sort would
        // need next, in the same order of marker interning.
        let first_missing = Cell::new(None);
        let mut keys = vec![None; history.representatives.len()];
        let mut lookup = |label: u8| {
            let i = usize::from(label);
            *keys[i].get_or_insert_with(|| {
                let entry = &entries[usize::from(history.representatives[i])];
                let marker = entry.marker().pep508();
                let included = self
                    .answers
                    .get(&(fork, marker))
                    .copied()
                    .unwrap_or_else(|| {
                        first_missing.set(first_missing.get().or(Some(marker)));
                        false
                    });
                key(entry, included)
            })
        };
        let mut compare = |left, right| lookup(left).cmp(&lookup(right));

        if let Some(permutation) = self.permutations.get(&id) {
            let mut valid = true;
            for check in &permutation.checks {
                let result = compare(check.left, check.right);
                if let Some(marker) = first_missing.get() {
                    return Some(Next::Missing(marker));
                }
                if result != check.result {
                    valid = false;
                    break;
                }
            }
            if valid {
                return Some(Next::Ready(Arc::clone(&permutation.indices)));
            }
        }
        let permutation = Permutation::learn(history, compare);
        let result = first_missing.get().map_or_else(
            || Next::Ready(Arc::clone(&permutation.indices)),
            Next::Missing,
        );
        // Check predictions in exactly the same way as completed sorts.
        // Each retry adds a known answer, at most one per distinct operand.
        self.remember(id, permutation);
        Some(result)
    }

    #[inline(never)]
    fn remember(&mut self, id: u32, permutation: Permutation) {
        self.indices += permutation.indices.len();
        if let Some(old) = self.permutations.insert(id, permutation) {
            self.indices -= old.indices.len();
        } else {
            self.oldest.push_back(id);
        }
        while self.indices > MAX_ORDER_INDICES || self.oldest.len() > MAX_ORDERS {
            let key = self.oldest.pop_front().expect("cache exceeds a limit");
            self.indices -= self
                .permutations
                .remove(&key)
                .expect("cached order")
                .indices
                .len();
        }
    }
}
