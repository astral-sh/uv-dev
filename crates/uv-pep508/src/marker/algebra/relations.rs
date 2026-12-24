//! Encode scalar Python predicates so a bitwise AND answers whether
//! they intersect. Propose a code from sample versions. Accept it only
//! if it agrees with the range traversal on every predicate admitted
//! so far, including both argument orders and all complements.
//!
//! A condition ordered before Python intersects a scalar predicate if
//! any child does. OR the children's codes separately for each polarity.

use std::sync::{LazyLock, Mutex};

use uv_pep440::Version;
use version_ranges::Ranges;

use super::{CanonicalMarkerValueVersion, Edges, INTERNER, InternerShared, NodeId, Variable};

const SCALAR: u16 = 1 << 15;
const ALL: u16 = SCALAR - 1;

static PROBES: LazyLock<[Version; 15]> = LazyLock::new(|| {
    [0, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 100].map(|minor| Version::new([3, minor]))
});

struct Index {
    catalog: Mutex<Catalog>,
    labels: boxcar::Vec<[u16; 2]>,
}

struct Catalog {
    scalars: Vec<(usize, u16)>,
    attempts: usize,
}

type Branches = [(Ranges<Version>, NodeId)];

fn agrees(left: &Branches, x: u16, right: &Branches, y: u16) -> bool {
    let mut actual = [[false; 2]; 2];
    for (a, u) in left {
        for (b, v) in right {
            if !b.is_disjoint(a) {
                actual[usize::from(u.is_false())][usize::from(v.is_false())] = true;
            }
        }
    }
    actual == [x, x ^ ALL].map(|i| [y, y ^ ALL].map(|j| i & j != 0))
}

fn signed(pair: [u16; 2], complement: bool) -> u16 {
    pair[usize::from(complement)] & ALL
}

impl Catalog {
    fn encode(&mut self, id: usize, edges: &Branches, shared: &InternerShared) -> Option<[u16; 2]> {
        if self.attempts >= 128
            || edges.len() > 3
            || edges.iter().any(|(_, c)| !c.is_true() && !c.is_false())
        {
            return None;
        }
        self.attempts += 1;
        let mut bits = 0;
        for (j, probe) in PROBES.iter().enumerate() {
            if edges
                .iter()
                .any(|(range, c)| c.is_true() && range.contains(probe))
            {
                bits |= 1 << j;
            }
        }
        if bits == ALL || bits == 0 {
            return None;
        }
        for &(previous, label) in &self.scalars {
            let Edges::Version { edges: prior } = &shared.nodes[previous].children else {
                return None;
            };
            if !agrees(edges, bits, prior, label) || !agrees(prior, label, edges, bits) {
                return None;
            }
        }
        self.scalars.push((id, bits));
        Some([bits | SCALAR, bits ^ ALL])
    }
}

/// Handle the checks that can finish before acquiring the interner lock.
/// Return before descending recursively for the remaining comparisons.
#[inline(never)]
pub(in crate::marker) fn predicate_disjoint(left: NodeId, right: NodeId) -> Option<bool> {
    static INDEX: Index = Index::new();
    if let Some(result) = left.is_disjoint_trivial(right) {
        return Some(result);
    }
    INDEX.query(|| &INTERNER.shared, left, right)
}

impl Index {
    const fn new() -> Self {
        Self {
            labels: boxcar::Vec::new(),
            catalog: Mutex::new(Catalog {
                scalars: Vec::new(),
                attempts: 0,
            }),
        }
    }

    fn children(&self, edges: &Edges) -> [u16; 2] {
        let mut unions = [0; 2];
        let mut unknown = [false; 2];
        for (index, child) in edges.nodes().enumerate() {
            if index >= 8 {
                return [0; 2];
            }
            if child.is_true() || child.is_false() {
                unions[usize::from(child.is_false())] = ALL;
            } else {
                let labels = self.labels[child.index()];
                for (i, complement) in [child.is_complement(), !child.is_complement()]
                    .into_iter()
                    .enumerate()
                {
                    let mask = signed(labels, complement);
                    unknown[i] |= mask == 0;
                    unions[i] |= mask;
                }
            }
        }
        [0, 1].map(|i| {
            if unknown[i] && unions[i] != ALL {
                0
            } else {
                unions[i]
            }
        })
    }

    /// Fill a prefix of the immutable nodes in creation order, so each
    /// child's labels are ready before its parent's. Bound the work for
    /// occasional queries that may never use the rest of the index.
    #[inline(never)]
    fn extend_through(&self, shared: &InternerShared, index: usize) {
        let mut catalog = self.catalog.lock().expect("poisoned predicate catalog");
        let start = self.labels.count();
        let python = Variable::Version(CanonicalMarkerValueVersion::PythonFullVersion);
        for id in (start..=index).take(64) {
            let node = &shared.nodes[id];
            let label = if node.var < python {
                self.children(&node.children)
            } else if node.var == python
                && let Edges::Version { edges } = &node.children
            {
                catalog.encode(id, edges, shared).unwrap_or_default()
            } else {
                [0; 2]
            };
            let position = self.labels.push(label);
            debug_assert_eq!(position, id);
        }
    }

    fn query<'a>(
        &self,
        shared: impl FnOnce() -> &'a InternerShared,
        left: NodeId,
        right: NodeId,
    ) -> Option<bool> {
        let (left_id, right_id) = (left.index(), right.index());
        let (lhs, rhs) = if let (Some(&lhs), Some(&rhs)) =
            (self.labels.get(left_id), self.labels.get(right_id))
        {
            (lhs, rhs)
        } else {
            self.extend_through(shared(), left_id.max(right_id));
            (*self.labels.get(left_id)?, *self.labels.get(right_id)?)
        };
        let left_mask = signed(lhs, left.is_complement());
        let right_mask = signed(rhs, right.is_complement());
        // Require a scalar operand, so we never bypass a conjunction
        // between two markers that both test platform keys.
        let scalar = (lhs[0] | rhs[0]) & SCALAR != 0;
        (scalar && left_mask != 0 && right_mask != 0).then_some(left_mask & right_mask == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Interner;
    use crate::{MarkerExpression, MarkerValueVersion};

    /// Check each indexed pair against the range traversal, including both
    /// argument orders and all polarities. Overflow the table to exercise
    /// lookup of old entries after reaching the limit.
    #[test]
    fn intersections_after_overflow() {
        let interner = Interner::default();
        let index = super::Index::new();
        let query = |a, b| index.query(|| &interner.shared, a, b);
        let mut guard = interner.lock();
        let mut nodes = Vec::new();
        for minor in 0..48 {
            for operator in ["==", ">", "<="] {
                for suffix in ["", ".0a1"] {
                    let specifier = format!("{operator}3.{minor}{suffix}")
                        .parse()
                        .expect("valid specifier");
                    nodes.push(guard.expression(MarkerExpression::Version {
                        key: MarkerValueVersion::PythonFullVersion,
                        specifier,
                    }));
                }
            }
        }
        let mut answers = [false; 2];
        let mut declined = false;
        for &left in &nodes {
            for &right in &nodes {
                if left.is_disjoint_trivial(right).is_some() {
                    continue;
                }
                for x in [left, left.not()] {
                    for y in [right, right.not()] {
                        if let Some(actual) = query(x, y) {
                            assert_eq!(actual, guard.is_disjoint_nontrivial(x, y));
                            answers[usize::from(actual)] = true;
                        } else {
                            declined = true;
                        }
                    }
                }
            }
        }
        assert_eq!(answers, [true; 2]);
        assert!(declined);
    }

    /// A platform condition can disappear from only one polarity. Also
    /// exercise the diagonal when the projection equals the other operand.
    #[test]
    fn project_platform_conditions() {
        use crate::{MarkerOperator, MarkerValueString};
        let interner = Interner::default();
        let index = super::Index::new();
        let query = |a, b| index.query(|| &interner.shared, a, b);
        let mut guard = interner.lock();
        let mut python = |s: &str| {
            guard.expression(MarkerExpression::Version {
                key: MarkerValueVersion::PythonFullVersion,
                specifier: s.parse().expect("valid specifier"),
            })
        };
        let x = python(">=3.12");
        let y = python("<3.13");
        let os = guard.expression(MarkerExpression::String {
            key: MarkerValueString::SysPlatform,
            operator: MarkerOperator::Equal,
            value: arcstr::literal!("linux"),
        });
        let gated = guard.and(os, x);
        let alternative = guard.and(os.not(), y);
        let split = guard.or(gated, alternative);
        for mixed in [gated, alternative, os, split] {
            for a in [mixed, mixed.not()] {
                for b in [x, x.not(), y, y.not()] {
                    for (left, right) in [(a, b), (b, a)] {
                        assert_eq!(
                            query(left, right),
                            Some(guard.is_disjoint_nontrivial(left, right))
                        );
                    }
                }
            }
        }
        assert_eq!(query(gated, alternative), None);
        assert_eq!(query(split, x), Some(false));
    }
}
