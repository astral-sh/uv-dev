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

/// Pack both nonterminal ordinals and signs, leaving a bit for the answer.
/// Large ordinals bypass the cache. No valid key is zero.
fn key(left: NodeId, right: NodeId) -> usize {
    const ORDINAL_BITS: u32 = (usize::BITS - 3) / 2;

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

fn bucket(key: usize) -> &'static [AtomicUsize; 2] {
    &RECENT[(key >> 3) % BUCKETS]
}

#[inline]
pub(in crate::marker) fn is_disjoint_nontrivial(left: NodeId, right: NodeId) -> bool {
    let key = key(left, right);
    if key != 0 {
        for slot in bucket(key) {
            // Either the old or the new word is a complete, tagged answer
            // about two immutable nodes.
            let word = slot.load(Ordering::Relaxed);
            if word & !ANSWER == key {
                return word & ANSWER != 0;
            }
        }
    }
    compare_uncached(left, right)
}

#[inline(never)]
fn compare_uncached(left: NodeId, right: NodeId) -> bool {
    let mut guard = INTERNER.lock();
    guard.state.comparison_key = key(left, right);
    let disjoint = guard.is_disjoint_nontrivial(left, right);
    guard.state.remember(disjoint)
}

impl super::InternerState {
    // Read the key back under the same lock. This avoids keeping it live
    // on the stack through recursive marker intersections.
    #[inline(never)]
    fn remember(&self, disjoint: bool) -> bool {
        let key = self.comparison_key;
        if key != 0 {
            let [newest, older] = bucket(key);
            older.store(newest.load(Ordering::Relaxed), Ordering::Relaxed);
            newest.store(key | if disjoint { ANSWER } else { 0 }, Ordering::Relaxed);
        }
        disjoint
    }
}
