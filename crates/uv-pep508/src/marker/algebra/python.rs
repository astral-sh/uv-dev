//! Skipping a marker comparison using Python version constraints.
//!
//! Each bit represents a half-open interval of Python versions. If on
//! every interval at least one of two markers is always false, the two
//! markers are disjoint. We also record where each marker is always true
//! to handle complemented edges.
//!
//! These summaries also let us prove an overlap. An unset always-false bit
//! means there is an accepting path within the bucket. At a Python decision,
//! we count exactly the edges intersecting that bucket. The variable order
//! guarantees that Python cannot be tested again below those edges. At any
//! other decision, one accepting child suffices.

use std::sync::LazyLock;

use super::{Bound, CanonicalMarkerValueVersion, Edges, Node, NodeId, Ranges, Variable, Version};

const WIDTH: usize = 10;
const SHIFT: usize = 3;
const ALL: usize = (1 << WIDTH) - 1;
pub(super) const INDEX_SHIFT: usize = SHIFT + WIDTH * 2;

static CUTS: LazyLock<[Version; WIDTH - 1]> =
    LazyLock::new(|| std::array::from_fn(|i| Version::new([3, 8 + i as u64])));

/// Include every bucket intersected by the range. At a cut, an excluded
/// upper bound keeps the bucket on its left and drops the one on its right.
fn versions(range: &Ranges<Version>) -> usize {
    let cuts = &*CUTS;
    let mut mask = 0;
    for (lo, hi) in range.iter() {
        let start = match lo {
            Bound::Unbounded => 0,
            Bound::Included(v) | Bound::Excluded(v) => cuts.partition_point(|cut| cut <= v),
        };
        let end = match hi {
            Bound::Unbounded => WIDTH,
            Bound::Included(v) => 1 + cuts.partition_point(|cut| cut <= v),
            Bound::Excluded(v) => 1 + cuts.partition_point(|cut| cut < v),
        };
        mask |= ((1 << end) - 1) & !((1 << start) - 1);
    }
    mask
}

const ALWAYS_FALSE: usize = ALL << SHIFT;
const ALWAYS_TRUE: usize = ALWAYS_FALSE << WIDTH;
const SUMMARY: usize = ALWAYS_FALSE | ALWAYS_TRUE;

#[inline]
fn summary(child: NodeId) -> usize {
    let bits = if child.0 <= 1 {
        ALWAYS_TRUE
    } else {
        child.0 & SUMMARY
    };
    if child.is_complement() {
        ((bits & ALWAYS_TRUE) >> WIDTH) | ((bits & ALWAYS_FALSE) << WIDTH)
    } else {
        bits
    }
}

#[inline]
pub(super) fn node_flags(node: &Node) -> usize {
    // Boolean variables sort after Python and platform keys. On long
    // chains of substring or extra predicates, no decision below this
    // one can narrow the set of Python versions.
    if matches!(node.children, Edges::Boolean { .. }) {
        0
    } else {
        range_flags(node)
    }
}

/// Only a bounded number of string and version variables can appear
/// above a Python version decision. Keep range processing off the stack
/// when constructing nodes during recursion over Boolean variables.
#[inline(never)]
fn range_flags(node: &Node) -> usize {
    if let Variable::Version(CanonicalMarkerValueVersion::PythonFullVersion) = node.var
        && let Edges::Version { edges } = &node.children
    {
        let mut flags = SUMMARY;
        for (range, child) in edges {
            let mask = versions(range) << SHIFT;
            // The child can affect the summary only on these intervals.
            flags &= !(mask | (mask << WIDTH)) | summary(*child);
        }
        return flags;
    }
    let mut flags = SUMMARY;
    for c in node.children.nodes() {
        flags &= summary(c);
        if flags == 0 {
            break;
        }
    }
    flags | super::platform::node_flags(node)
}

impl NodeId {
    // Return before starting the recursive comparison so these temporaries
    // do not add to its stack usage.
    #[inline(never)]
    pub(in crate::marker) fn known_disjoint(self, other: Self) -> Option<bool> {
        if let Some(answer) = self.is_disjoint_trivial(other) {
            return Some(answer);
        }

        // Normalizing two platform markers can intern a marker whose
        // spelling is visible in a later export.
        if self.0 & other.0 & super::platform::PLATFORM_KEY != 0 {
            return None;
        }

        let left = summary(self);
        let right = summary(other);
        if (left | right) & ALWAYS_FALSE == ALWAYS_FALSE {
            return Some(true);
        }

        // If one marker always applies in a bucket, an accepting path
        // through the other marker in that bucket witnesses an overlap.
        let left_true = (left & ALWAYS_TRUE) >> WIDTH;
        let right_true = (right & ALWAYS_TRUE) >> WIDTH;
        if (left_true & !right) | (right_true & !left) != 0 {
            return Some(false);
        }
        None
    }
}
