//! Allow one version cut per marker key within the supported environments.
//! Boolean operations on these markers can negate or combine conditions
//! without having to order two different bounds on the same key.
//! Check the input partition, preferences, and every dependency used
//! to justify or reject an assignment. Fall back to ordinary search
//! as soon as a second cut is needed.

use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::Bound;
use uv_distribution_types::RequiresPython;
use uv_pep440::Version;
use uv_pep508::{
    CanonicalMarkerValueString, CanonicalMarkerValueVersion, MarkerTree, MarkerTreeKind,
};

#[derive(Eq, PartialEq, Hash, Clone, Copy, Debug)]
enum Key {
    String(CanonicalMarkerValueString),
    Version(CanonicalMarkerValueVersion),
}

#[derive(Clone)]
pub(super) struct Boundaries<'scope> {
    python: &'scope RequiresPython,
    cuts: FxHashMap<Key, Bound<Version>>,
    seen: FxHashSet<MarkerTree>,
}

impl<'scope> Boundaries<'scope> {
    pub(super) fn new(python: &'scope RequiresPython) -> Self {
        Self {
            python,
            cuts: FxHashMap::default(),
            seen: FxHashSet::default(),
        }
    }

    fn insert(&mut self, key: Key, lower: Bound<&Version>) -> Option<()> {
        if lower == Bound::Unbounded || self.cuts.get(&key).map(Bound::as_ref) == Some(lower) {
            return Some(());
        }
        if key == Key::Version(CanonicalMarkerValueVersion::PythonFullVersion)
            && self.python.split(lower.cloned()).is_none()
        {
            return Some(());
        }
        if self.cuts.insert(key, lower.cloned()).is_some() {
            return None;
        }
        Some(())
    }

    pub(super) fn check(&mut self, marker: MarkerTree) -> Option<()> {
        if !self.seen.insert(marker) {
            return Some(());
        }
        match marker.kind() {
            MarkerTreeKind::True | MarkerTreeKind::False => Some(()),
            // The branches cover the version line without gaps.
            // Every finite cut is the lower bound of one of them.
            MarkerTreeKind::Version(test) => {
                let key = Key::Version(test.key());
                test.edges().try_for_each(|(ranges, child)| {
                    for (lower, _) in ranges.iter() {
                        self.insert(key, lower)?;
                    }
                    self.check(child)
                })
            }
            MarkerTreeKind::VersionString(test) => {
                let key = Key::String(test.key());
                test.edges().try_for_each(|(ranges, child)| {
                    for (lower, _) in ranges.iter() {
                        self.insert(key, lower)?;
                    }
                    self.check(child)
                })
            }
            MarkerTreeKind::String(test) => {
                test.children().try_for_each(|(_, child)| self.check(child))
            }
            MarkerTreeKind::Extra(test) => {
                test.children().try_for_each(|(_, child)| self.check(child))
            }
            MarkerTreeKind::In(test) => {
                test.children().try_for_each(|(_, child)| self.check(child))
            }
            MarkerTreeKind::Contains(test) => {
                test.children().try_for_each(|(_, child)| self.check(child))
            }
            MarkerTreeKind::List(test) => {
                test.children().try_for_each(|(_, child)| self.check(child))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Boundaries;
    use std::error::Error;
    use uv_distribution_types::RequiresPython;
    /// Specializing these two requirements in a different order could
    /// serialize different wildcard precisions. Reject this combination.
    #[test]
    fn two_version_boundaries() -> Result<(), Box<dyn Error>> {
        let low = "python_full_version < '3.13'".parse()?;
        let high = "python_full_version >= '3.14'".parse()?;
        let complex="(extra == 'a' and python_full_version >= '3.14') or ((extra == 'a' or extra == 'b') and python_full_version != '3.13.0.*' and python_full_version < '3.13.1')".parse()?;
        let wide = RequiresPython::from_specifiers(">=3.12".parse()?);
        let mut check = Boundaries::new(&wide);
        assert!(check.check(low).is_some());
        assert!(check.check(high).is_none());
        assert!(Boundaries::new(&wide).check(complex).is_none());

        let narrow = RequiresPython::from_specifiers(">=3.12,<3.14".parse()?);
        let mut check = Boundaries::new(&narrow);
        assert!(check.check(low).is_some());
        assert!(check.check(high).is_some());
        assert!(check.check(low.negate()).is_some());
        Ok(())
    }
}
