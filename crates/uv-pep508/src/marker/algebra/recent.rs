//! Reuse completed disjointness checks from the global interner.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{INTERNER, NodeId};

const BUCKETS: usize = 512;

// Preference sorting compares a fork (left) with many sibling markers (right).
// Index by the sibling so scanning one list leaves answers for the next list.
// A second slot keeps one collision from immediately evicting a useful pair.
static RECENT: [[AtomicUsize; 2]; BUCKETS] =
    [const { [const { AtomicUsize::new(0) }; 2] }; BUCKETS];

// The lowest three bits hold the right complement, left complement and answer.
const ANSWER: usize = 1 << 2;
const ORDINAL_BITS: u32 = (usize::BITS - 3) / 2;

/// Pack both nonterminal ordinals and signs, leaving a bit for the answer.
/// Large ordinals bypass the cache. No valid key is zero.
#[inline]
fn key(left: NodeId, right: NodeId) -> usize {
    let first = left.index() + 1;
    let second = right.index() + 1;
    if (first | second) >> ORDINAL_BITS != 0 {
        return 0;
    }
    (first << (ORDINAL_BITS + 3))
        | (second << 3)
        | (usize::from(left.is_complement()) << 1)
        | usize::from(right.is_complement())
}

#[inline]
fn bucket(key: usize) -> &'static [AtomicUsize; 2] {
    &RECENT[(key >> 3) % BUCKETS]
}

#[inline(never)]
pub(in crate::marker) fn lookup(left: NodeId, right: NodeId) -> Option<bool> {
    let key = key(left, right);
    if key != 0 {
        for slot in bucket(key) {
            // Either the old or the new word is a complete, tagged answer
            // about two immutable nodes.
            let word = slot.load(Ordering::Relaxed);
            if word & !ANSWER == key {
                return Some(word & ANSWER != 0);
            }
        }
    }
    None
}

// Compute the key while acquiring the guard. Then only the guard needs to
// survive the walk, just as in an uncached comparison. Keeping this function
// out of line avoids reserving stack for cache setup throughout the recursion.
#[inline(never)]
pub(in crate::marker) fn begin(left: NodeId, right: NodeId) -> super::InternerGuard<'static> {
    let mut guard = INTERNER.lock();
    guard.state.comparison_key = key(left, right);
    guard
}

impl super::InternerGuard<'_> {
    /// Publish the completed answer while still holding the lock.
    #[inline(never)]
    pub(in crate::marker) fn publish(&self, disjoint: bool) {
        let key = self.state.comparison_key;
        if key != 0 {
            let [newest, older] = bucket(key);
            older.store(newest.load(Ordering::Relaxed), Ordering::Relaxed);
            newest.store(key | if disjoint { ANSWER } else { 0 }, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeId, ORDINAL_BITS, key};

    #[test]
    fn both_ordinals_must_fit() {
        // The stored ordinals are one-based.
        let limit = 1 << ORDINAL_BITS;
        let last = NodeId::new(limit - 2, 0);
        let oversized = NodeId::new(limit - 1, 0);
        let first = NodeId::new(0, 0);

        assert_ne!(key(first, last), 0);
        assert_ne!(key(last, first), 0);
        assert_eq!(key(first, oversized), 0);
        assert_eq!(key(oversized, first), 0);
    }
}
