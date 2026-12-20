//! Test disjointness by looking for a common satisfying assignment.
//!
//! Each pending pair represents two functions under the same assignment to
//! their earlier variables. Split on the earliest remaining variable. A single
//! overlap witnesses an overlap of the roots. If no pair remains, the two
//! functions are disjoint. Only use this test over the full decision domain.

use std::cmp::Ordering;
use std::ops::ControlFlow;
use version_ranges::Ranges;

use super::{Edges, INTERNER, NodeId};

const WIDTH: usize = 4;
const BUDGET: usize = 128;
type Pair = (NodeId, NodeId);

enum Stop {
    Limit,
    Witness,
}

struct Probe {
    pending: [Pair; WIDTH],
    len: usize,
    remaining: usize,
}

impl Probe {
    #[inline]
    fn charge(&mut self) -> ControlFlow<Stop> {
        match self.remaining.checked_sub(1) {
            None => ControlFlow::Break(Stop::Limit),
            Some(n) => {
                self.remaining = n;
                ControlFlow::Continue(())
            }
        }
    }

    #[inline]
    fn require(&mut self, x: NodeId, y: NodeId) -> ControlFlow<Stop> {
        match x.is_disjoint_trivial(y) {
            Some(false) => return ControlFlow::Break(Stop::Witness),
            Some(true) => {}
            None => {
                if !self.pending[..self.len].contains(&(x, y)) {
                    let Some(slot) = self.pending.get_mut(self.len) else {
                        return ControlFlow::Break(Stop::Limit);
                    };
                    *slot = (x, y);
                    self.len += 1;
                }
            }
        }
        ControlFlow::Continue(())
    }

    fn ranges<T: Ord + Clone>(
        &mut self,
        x: NodeId,
        a: &[(Ranges<T>, NodeId)],
        y: NodeId,
        b: &[(Ranges<T>, NodeId)],
    ) -> ControlFlow<Stop> {
        for (range, i) in a {
            for (other, j) in b {
                // Charge for every range test, including non-overlaps.
                self.charge()?;
                if !other.is_disjoint(range) {
                    self.require(i.negate(x), j.negate(y))?;
                }
            }
        }
        ControlFlow::Continue(())
    }

    fn visit(&mut self, x: NodeId, left: &Edges, y: NodeId, right: &Edges) -> ControlFlow<Stop> {
        match (left, right) {
            (Edges::Version { edges: a }, Edges::Version { edges: b }) => self.ranges(x, a, y, b),
            (Edges::String { edges: a }, Edges::String { edges: b }) => self.ranges(x, a, y, b),
            (Edges::Boolean { high, low }, Edges::Boolean { high: h, low: l }) => {
                self.charge()?;
                self.require(high.negate(x), h.negate(y))?;
                self.charge()?;
                self.require(low.negate(x), l.negate(y))
            }
            _ => unreachable!("edges of the same variable have the same type"),
        }
    }

    fn search(&mut self) -> ControlFlow<Stop> {
        let shared = &INTERNER.shared;
        while self.len != 0 {
            self.charge()?;
            self.len -= 1;
            let (x, y) = self.pending[self.len];
            let (a, b) = (shared.node(x), shared.node(y));
            let (parent, edges, rest) = match a.var.cmp(&b.var) {
                Ordering::Equal => {
                    self.visit(x, &a.children, y, &b.children)?;
                    continue;
                }
                Ordering::Less => (x, &a.children, y),
                Ordering::Greater => (y, &b.children, x),
            };
            for edge in edges.nodes() {
                self.charge()?;
                self.require(edge.negate(parent), rest)?;
            }
        }
        ControlFlow::Continue(())
    }
}

// Finish the probe before entering the recursive platform or fallback walk.
#[inline(never)]
fn search(left: NodeId, right: NodeId) -> Option<bool> {
    let mut probe = Probe {
        pending: [(left, right); WIDTH],
        len: 1,
        remaining: BUDGET,
    };
    match probe.search() {
        ControlFlow::Break(Stop::Limit) => None,
        ControlFlow::Break(Stop::Witness) => Some(false),
        ControlFlow::Continue(()) => Some(true),
    }
}

mod memo {
    use super::NodeId;
    use super::search;
    use std::sync::atomic::{AtomicU64, Ordering};
    const INDEX_BITS: u32 = 9;
    const ANSWERS: u64 = 0xffff;
    static CACHE: [AtomicU64; 1 << INDEX_BITS] = [const { AtomicU64::new(0) }; 1 << INDEX_BITS];

    struct Lookup {
        slot: &'static AtomicU64,
        tag: u64,
        shift: usize,
    }

    impl Lookup {
        #[inline]
        fn new(x: NodeId, y: NodeId) -> Option<Self> {
            if (x.0 | y.0) >= 1 << 24 {
                return None;
            }

            // Use three low bits of the right node's index to select an answer.
            // The tag retains both IDs in operand order, including all flag bits.
            let cell = (y.0 >> 3) & 7;
            let group = (y.0 & 7) | ((y.0 >> 6) << 3);
            let key = ((x.0 as u64) << 24) | (group as u64);
            let index = key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (u64::BITS - INDEX_BITS);
            Some(Self {
                slot: &CACHE[usize::try_from(index).expect("index uses nine bits")],
                tag: key << 16,
                shift: 2 * cell,
            })
        }
    }

    /// Group answers for adjacent right nodes. A cell can record either a
    /// completed answer or a probe that exceeded its work or space budget.
    #[inline]
    pub(super) fn query(left: NodeId, right: NodeId) -> Option<bool> {
        let lookup = Lookup::new(left, right)?;
        let word = lookup.slot.load(Ordering::Relaxed);
        let prior = if word & !ANSWERS == lookup.tag {
            word
        } else {
            lookup.tag
        };
        match (prior >> lookup.shift) & 3 {
            1 => Some(false),
            2 => Some(true),
            3 => None,
            _ => fill(left, right, &lookup, prior),
        }
    }

    #[inline(never)]
    fn fill(left: NodeId, right: NodeId, lookup: &Lookup, prior: u64) -> Option<bool> {
        let result = search(left, right);
        let bits = match result {
            Some(false) => 1,
            Some(true) => 2,
            None => 3,
        };
        // Interned nodes live for the process lifetime. Publishing the entire
        // tag and its cells in one store allows races to evict entries safely.
        lookup
            .slot
            .store(prior | (bits << lookup.shift), Ordering::Relaxed);
        result
    }
}

/// Decline roots whose comparison requires platform exclusions.
#[inline]
pub(in crate::marker) fn get(left: NodeId, right: NodeId) -> Option<bool> {
    if left.tests_platform_key() && right.tests_platform_key() {
        return None;
    }
    memo::query(left, right)
}
