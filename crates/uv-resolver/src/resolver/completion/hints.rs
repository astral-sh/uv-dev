//! Propose a version for each name in each initial fork. More specific
//! lockfile markers give useful hints even when not all the versions
//! have markers. The proof checks preference order independently.
use smallvec::SmallVec;
use uv_pep508::marker::local::{Arena, Marker};

/// Combining exclusions in order retains every prefix in the interner.
/// Merge halves, so disjoint predicates contribute to only logarithmically
/// many intermediate unions.
fn intersection<'id>(arena: &Arena<'id>, markers: &[Marker<'id>]) -> Option<Marker<'id>> {
    match markers {
        [] => None,
        [marker] => Some(*marker),
        _ => {
            let (a, b) = markers.split_at(markers.len() / 2);
            Some(arena.and(intersection(arena, a)?, intersection(arena, b)?))
        }
    }
}

use super::{
    Cell, CellSet, FxHashMap, InstalledPackagesProvider, PackageName, Regions, ResolverState,
    Version, Window,
};

pub(super) struct Hints(FxHashMap<PackageName, Vec<(Version, CellSet)>>);

impl Hints {
    pub(super) fn new<I: InstalledPackagesProvider>(
        cells: &[Cell],
        state: &ResolverState<I>,
        r: &mut Regions<'_>,
    ) -> Option<Self> {
        let empty = CellSet::matching(cells, |_| false);
        let mut initial: FxHashMap<_, SmallVec<[usize; 1]>> = FxHashMap::default();
        for (i, (env, _)) in cells.iter().enumerate() {
            initial.entry(env.fork_markers()?).or_default().push(i);
        }
        let mut hints = FxHashMap::default();
        // Hints span the entire partition, even when we emit it in
        // batches. Allow at most 8 MiB of retained u64 masks.
        let mut words: usize = 1 << 20;
        for (name, entries) in state.preferences.by_name() {
            let first = entries.first()?.pin().version();
            if entries.iter().all(|e| e.pin().version() == first) {
                words = words.checked_sub(empty.0.len())?;
                hints.insert(name.clone(), vec![(first.clone(), r.all.clone())]);
                continue;
            }
            let mut unmarked = None;
            // Use at most one word per fork for this package's
            // marked-version masks. A lock with a distinct release in
            // every region is better served by individual solves.
            let limit = cells.len() / empty.0.len();
            let mut marked = FxHashMap::default();
            for e in entries {
                let v = e.pin().version();
                let m = e.marker().combined();
                if m.is_true() {
                    unmarked = unmarked.max(Some(v));
                    continue;
                }
                let (scope, outside) = marked
                    .entry(v)
                    .or_insert_with(|| (empty.clone(), Vec::new()));
                if let Some(cell) = initial.get(&m) {
                    for &i in cell {
                        scope.insert(i);
                    }
                } else {
                    outside.push(r.arena.import(m).negate());
                }
                if marked.len() > limit {
                    return None;
                }
            }
            let mut proposals = Vec::new();
            let mut remainder = r.all.clone();
            let mut marked: Vec<_> = marked.into_iter().collect();
            marked.sort_unstable_by(|(x, _), (y, _)| y.cmp(x));
            for (v, (mut scope, outside)) in marked {
                if let Some(excluded) = intersection(&r.arena, &outside) {
                    // Find the regions touched by any marker for this version in one pass.
                    scope.unite(r.touches(excluded.negate())?);
                }
                let assign = remainder.intersect(&scope);
                if !assign.empty() {
                    proposals.push((v.clone(), assign));
                    remainder = remainder.without(&scope);
                }
            }
            if let Some(v) = unmarked.filter(|_| !remainder.empty()) {
                proposals.push((v.clone(), remainder));
            }
            words = words.checked_sub(empty.0.len().checked_mul(proposals.len())?)?;
            hints.insert(name.clone(), proposals);
        }
        Some(Self(hints))
    }
    pub(super) fn versions(
        &self,
        name: &PackageName,
        window: Window,
    ) -> impl Iterator<Item = (&Version, CellSet)> {
        self.0
            .get(name)
            .into_iter()
            .flatten()
            .map(move |(v, cells)| (v, cells.slice(window.clone())))
    }
}

impl CellSet {
    /// Renumber the cells in this window to start at zero.
    fn slice(&self, window: Window) -> Self {
        let skip = window.start / 64;
        let shift = window.start % 64;
        let len = window.len();
        let mut bits: Box<[u64]> = (skip..skip + len.div_ceil(64))
            .map(|i| {
                let first = self.0[i] >> shift;
                if shift == 0 {
                    first
                } else {
                    first | (self.0.get(i + 1).copied().unwrap_or(0) << (64 - shift))
                }
            })
            .collect();
        if !len.is_multiple_of(64)
            && let Some(last) = bits.last_mut()
        {
            *last &= (1 << (len % 64)) - 1;
        }
        Self(bits)
    }

    /// Absolute indices of the first contiguous run of set bits in the window.
    pub(super) fn first_run(&self, window: Window) -> Option<(usize, usize)> {
        let (start, end) = (window.start, window.end);
        let mut cells = window;
        let first = cells.find(|i| self.contains(i - start))?;
        let retry = cells.find(|i| !self.contains(i - start)).unwrap_or(end);
        Some((first, retry))
    }

    #[cfg(test)]
    fn visit(&self, mut cell: impl FnMut(usize)) {
        for (i, bits) in self.0.iter().copied().enumerate() {
            let mut rest = bits;
            while rest != 0 {
                cell(64 * i + rest.trailing_zeros() as usize);
                rest &= rest - 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CellSet;
    #[test]
    fn renumbers_every_window() {
        let bits = CellSet(vec![153_275, u64::MAX << 47, 0x0001_8031_fa97].into());
        for a in 0..=192 {
            for b in a..=192 {
                let local = bits.slice(a..b);
                let mut indices = Vec::new();
                local.visit(|i| indices.push(i));
                let expected: Vec<_> = (a..b)
                    .filter(|&i| bits.contains(i))
                    .map(|i| i - a)
                    .collect();
                assert_eq!(indices, expected);
                let run = (a..b).find(|&i| bits.contains(i)).map(|first| {
                    let end = (first..b).find(|&i| !bits.contains(i)).unwrap_or(b);
                    (first, end)
                });
                assert_eq!(local.first_run(a..b), run);
            }
        }
    }
}
