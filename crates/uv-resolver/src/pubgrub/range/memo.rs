//! Share unions reached repeatedly when solving several extras of the same
//! package. Entries retain both range representations so a hit can return
//! the original bounds without changing diagnostics or propagation.
use super::{MemoEntry, Pair, Range, Repr};
use hashbrown::HashTable;
use pubgrub::Ranges;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use uv_pep440::Version;

type Key = (u32, u32);
type Saved<T> = Arc<MemoEntry<T>>;

/// A bounded table for one package in a resolution. Entries own only their
/// version ranges, so they cannot keep the cache alive.
pub(crate) struct UnionCache<T>(Mutex<Entries<T>>);

struct Entries<T> {
    pins: HashTable<(u64, Saved<T>)>,
    outputs: FxHashMap<Key, Saved<T>>,
    retained: usize,
}

impl<T> std::fmt::Debug for UnionCache<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnionCache").finish_non_exhaustive()
    }
}

impl<T> Default for UnionCache<T> {
    fn default() -> Self {
        Self(Mutex::new(Entries {
            pins: HashTable::new(),
            outputs: FxHashMap::default(),
            retained: 0,
        }))
    }
}

const MAX_PINS: usize = 1024;
const INTERVAL_BUDGET: usize = 128 * 1024;

impl Entries<Version> {
    /// Assign an ID on insertion. The two tables are append-only.
    fn entry(&self, pair: Pair<Ranges<Version>>) -> Saved<Version> {
        let id = u32::try_from(self.pins.len() + self.outputs.len())
            .expect("size bounded by pin and interval limits");
        Arc::new(MemoEntry { id, pair })
    }

    fn pin(&mut self, p: Pair<&Ranges<Version>>) -> Option<Saved<Version>> {
        if p.encoded_versions.iter().nth(1).is_some()
            || p.canonical_versions
                .is_some_and(|r| r.iter().nth(1).is_some())
        {
            return None;
        }
        let mut hash = FxHasher::default();
        p.encoded_versions.hash(&mut hash);
        p.canonical_versions.hash(&mut hash);
        let hash = hash.finish();
        if let Some((_, entry)) = self.pins.find(hash, |(h, entry)| {
            *h == hash && exact_pin(entry.pair.as_ref(), p)
        }) {
            return Some(entry.clone());
        }
        if self.pins.len() == MAX_PINS {
            return None;
        }
        let entry = self.entry(p.cloned());
        self.pins
            .insert_unique(hash, (hash, entry.clone()), |(h, _)| *h);
        Some(entry)
    }

    fn operand(&mut self, r: &Range<Version>, cache: &Arc<UnionCache<Version>>) -> Option<u32> {
        if let Repr::Shared(Some(owner), entry) = &r.0
            && Arc::ptr_eq(owner, cache)
        {
            return Some(entry.id);
        }
        Some(self.pin(r.data())?.id)
    }

    /// Account for both sets of bounds when a result has two representations.
    fn save(
        &mut self,
        key: Key,
        pair: Pair<Ranges<Version>>,
        cache: &Arc<UnionCache<Version>>,
    ) -> Range<Version> {
        let cost = 1
            + pair.encoded_versions.iter().count()
            + pair
                .canonical_versions
                .as_ref()
                .map_or(0, |r| r.iter().count());
        if cost > INTERVAL_BUDGET - self.retained {
            return Range::from_owned(pair);
        }
        self.retained += cost;
        let saved = self.entry(pair);
        let old = self.outputs.insert(key, saved.clone());
        debug_assert!(old.is_none());
        Range(Repr::Shared(Some(cache.clone()), saved))
    }
}

/// Input interning distinguishes equivalent endpoints with different
/// spellings. Do not normalize trailing zeros or swap operand order.
fn exact_bound(left: Bound<&Version>, right: Bound<&Version>) -> bool {
    match (left, right) {
        (Bound::Included(x), Bound::Included(y)) | (Bound::Excluded(x), Bound::Excluded(y)) => {
            x.same_encoding(y)
        }
        (Bound::Unbounded, Bound::Unbounded) => true,
        _ => false,
    }
}

fn exact_span(left: &Ranges<Version>, right: &Ranges<Version>) -> bool {
    match (left.iter().next(), right.iter().next()) {
        (None, None) => true,
        (Some((left_start, left_end)), Some((right_start, right_end))) => {
            exact_bound(left_start, right_start) && exact_bound(left_end, right_end)
        }
        _ => false,
    }
}

fn exact_pin(left: Pair<&Ranges<Version>>, right: Pair<&Ranges<Version>>) -> bool {
    exact_span(left.encoded_versions, right.encoded_versions)
        && match (left.canonical_versions, right.canonical_versions) {
            (None, None) => true,
            (Some(x), Some(y)) => exact_span(x, y),
            _ => false,
        }
}

impl Range<Version> {
    pub(crate) fn share(&mut self, cache: &Arc<UnionCache<Version>>) {
        let mut entries = cache.0.lock().expect("unpoisoned union cache");
        if let Some(token) = entries.pin(self.data()) {
            self.0 = Repr::Shared(Some(cache.clone()), token);
        }
    }

    pub(super) fn reused_union(&self, other: &Self) -> Option<Self> {
        let ((Repr::Shared(Some(cache), _), _) | (_, Repr::Shared(Some(cache), _))) =
            (&self.0, &other.0)
        else {
            return None;
        };
        let mut entries = cache.0.lock().expect("unpoisoned union cache");
        let key = (
            entries.operand(self, cache)?,
            entries.operand(other, cache)?,
        );
        if let Some(hit) = entries.outputs.get(&key) {
            return Some(Self(Repr::Shared(Some(cache.clone()), hit.clone())));
        }
        Some(entries.save(key, self.operation_parts(other, Ranges::union), cache))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn with(c: &Arc<UnionCache<Version>>, v: &str) -> Range<Version> {
        let mut p = Range::singleton(v.parse().unwrap());
        p.share(c);
        p
    }
    fn check(l: &Range<Version>, r: &Range<Version>) -> Range<Version> {
        let computed = l.compute_union(r);
        let got = l.union(r);
        assert_eq!(got, computed);
        assert_eq!(got.to_string(), computed.to_string());
        assert_eq!(
            format!("{:?}", got.data()),
            format!("{:?}", computed.data())
        );
        got
    }
    #[test]
    fn cached_bounds_and_operand_order() {
        let cache = Arc::new(UnionCache::default());
        let other = Arc::new(UnionCache::default());
        let base = with(&cache, "2.0");
        for version in [
            "1",
            "1.0",
            "1.0.0",
            "0.1.0+local",
            "2a3",
            "3.post1",
            "2.0.dev7",
        ] {
            for memo in [&cache, &other] {
                let first = with(memo, version);
                let second = with(memo, version);
                check(&base, &first);
                check(&first, &base);
                check(&first, &first);
                let got = check(&base, &first);
                let again = check(&base, &second);
                match (&got.0, &again.0) {
                    (Repr::Shared(_, saved), Repr::Shared(_, reused)) => {
                        assert!(Arc::ptr_eq(saved, reused));
                    }
                    _ => panic!("expected the cached result"),
                }
            }
        }
        drop(base);
        assert_eq!(Arc::strong_count(&cache), 1);
        assert_eq!(Arc::strong_count(&other), 1);
    }

    #[test]
    fn no_recursive_ownership_or_unbounded_retention() {
        let c = Arc::new(UnionCache::default());
        let a = with(&c, "1");
        let b = with(&c, "2");
        c.0.lock().unwrap().retained = INTERVAL_BUDGET - 10;
        let mut prior = a.clone();
        for _ in 0..20 {
            prior = prior.union(&b); // Each new ID is used as a key on the next iteration.
        }
        drop((a, b, prior));
        let state = c.0.lock().unwrap();
        assert!(state.retained <= INTERVAL_BUDGET);
        assert!(!state.outputs.is_empty());

        assert_eq!(Arc::strong_count(&c), 1);
    }
}
