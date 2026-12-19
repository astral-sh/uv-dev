//! A platform branch can hide an early contradiction between the Python
//! versions of two forks. When every live path requires the same Python
//! interval, we can reuse that fact across different disjointness queries.
use std::cmp::Ordering;

use super::{
    CanonicalMarkerValueVersion, Edges, InternerShared, NodeId, Ranges, Variable, Version,
};

const PYTHON: Variable = Variable::Version(CanonicalMarkerValueVersion::PythonFullVersion);

/// Each bit identifies an interval. A set bit means a disjointness proof
/// succeeded against that interval.
struct Interval {
    versions: Ranges<Version>,
    disjoint: u64,
}

#[derive(Clone, Copy)]
struct Entry {
    marker: NodeId,
    interval: Option<u8>,
}

#[derive(Default)]
pub(super) struct PythonRanges {
    cache: Box<[Option<Entry>]>,
    ranges: Vec<Interval>,
}

impl PythonRanges {
    // Cap both the space and the work spent looking for a shortcut. A cache
    // miss, a full table, or an exhausted budget can only lose a proof.
    const SLOTS: usize = 4096;
    const EDGE_BUDGET: usize = 128;

    pub(super) fn proves_disjoint(
        &mut self,
        shared: &InternerShared,
        x: NodeId,
        y: NodeId,
    ) -> bool {
        if shared.node(x).var > PYTHON || shared.node(y).var > PYTHON {
            return false;
        }
        if self.cache.is_empty() {
            self.cache = vec![None; Self::SLOTS].into_boxed_slice();
        }
        let mut budget = Self::EDGE_BUDGET;
        let Some(left) = self.required(shared, x, &mut budget) else {
            return false;
        };
        let Some(right) = self.required(shared, y, &mut budget) else {
            return false;
        };
        self.ranges[usize::from(left)].disjoint & (1 << right) != 0
    }

    fn required(&mut self, shared: &InternerShared, id: NodeId, budget: &mut usize) -> Option<u8> {
        let slot = (id.index() * 2 + usize::from(id.is_complement())) % Self::SLOTS;
        if let Some(entry) = self.cache[slot]
            && entry.marker == id
        {
            return entry.interval;
        }
        let result = self.find_interval(shared, id, budget);
        self.cache[slot] = Some(Entry {
            marker: id,
            interval: result,
        });
        result
    }

    #[inline(never)]
    fn find_interval(
        &mut self,
        shared: &InternerShared,
        id: NodeId,
        budget: &mut usize,
    ) -> Option<u8> {
        let node = shared.node(id);
        match node.var.cmp(&PYTHON) {
            Ordering::Greater => None,
            Ordering::Equal => {
                let Edges::Version { edges } = &node.children else {
                    return None;
                };
                *budget = budget.checked_sub(edges.len())?;
                let mut live = edges
                    .iter()
                    .filter(|(_, child)| !child.negate(id).is_false());
                let (range, _) = live.next()?;
                if live.next().is_some() {
                    return None;
                }
                self.intern(range)
            }
            Ordering::Less => {
                // Only the finite set of keys before Python can recur here.
                let mut common = None;
                for child in node.children.nodes() {
                    *budget = budget.checked_sub(1)?;
                    let child = child.negate(id);
                    if child.is_false() {
                        continue;
                    }
                    if child.is_true() {
                        return None;
                    }
                    let interval = self.required(shared, child, budget)?;
                    if common.is_some_and(|old| old != interval) {
                        return None;
                    }
                    common = Some(interval);
                }
                common
            }
        }
    }

    fn intern(&mut self, range: &Ranges<Version>) -> Option<u8> {
        if let Some(index) = self.ranges.iter().position(|row| row.versions == *range) {
            return u8::try_from(index).ok();
        }
        let index = u8::try_from(self.ranges.len()).ok()?;
        let bit = 1_u64.checked_shl(u32::from(index))?;
        let mut disjoint = 0;
        for (i, row) in self.ranges.iter_mut().enumerate() {
            if row.versions.is_disjoint(range) {
                row.disjoint |= bit;
                disjoint |= 1 << i;
            }
        }
        self.ranges.push(Interval {
            versions: range.clone(),
            disjoint,
        });
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::PythonRanges;
    use crate::MarkerTree;
    use crate::marker::algebra::INTERNER;

    fn marker(text: &str) -> MarkerTree {
        text.parse().unwrap()
    }

    #[test]
    fn share_python_range_across_different_platforms() {
        let before = marker("python_full_version < '3.12'");
        let after = before.negate();
        let pypy = marker("implementation_name == 'pypy'");
        let arm = marker("platform_machine == 'arm64'");
        let fast = marker("extra == 'fast'");
        let mut ranges = PythonRanges::default();

        for (x, y) in [(before, after), (pypy.and(before), arm.and(after))] {
            assert!(ranges.proves_disjoint(&INTERNER.shared, x.0, y.0));
            assert!(x.is_disjoint(y));
            assert!(y.is_disjoint(x));
            assert_eq!(ranges.ranges.len(), 2);
        }

        // A version can now satisfy both markers under this implementation.
        let fallback = after.or(pypy.and(before));
        assert!(!ranges.proves_disjoint(&INTERNER.shared, fallback.0, before.0));
        assert!(!fallback.is_disjoint(before));

        // Either Python edge can lead to a solution depending on the extra.
        let conditional = fast.and(after).or(fast.negate().and(before));
        assert!(!ranges.proves_disjoint(&INTERNER.shared, before.0, conditional.0));
        assert!(!before.is_disjoint(conditional));
    }

    #[test]
    fn range_cache_is_optional() {
        let mut ranges = PythonRanges::default();
        for minor in 1..=40 {
            let before = marker(&format!("python_full_version < '3.{minor}'"));
            assert_eq!(
                ranges.proves_disjoint(&INTERNER.shared, before.0, before.negate().0),
                minor <= 32
            );
            assert!(before.is_disjoint(before.negate()));
        }
        assert_eq!(ranges.ranges.len(), 64);
    }
}
