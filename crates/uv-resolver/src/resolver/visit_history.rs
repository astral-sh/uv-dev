use std::collections::hash_map::Entry;
use std::sync::Arc;

use itertools::Itertools;
use pubgrub::Id;
use rustc_hash::FxHashMap;
use tracing::debug;
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::MarkerTree;
use uv_resolver_types::PackageNodeKind;

use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner};
use crate::resolver::ForkedDependencies;

/// Prefetch counts only unmarked base packages. Each name has at most one such
/// node in the package store, so these counts can use the same IDs as the solver.
pub(super) fn base_name(package: &PubGrubPackage) -> Option<&PackageName> {
    match &**package {
        PubGrubPackageInner::Package {
            name,
            kind: PackageNodeKind::Base,
            marker: MarkerTree::TRUE,
        } => Some(name),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visit {
    Tried,
    DependenciesAdded,
}

#[derive(Clone)]
pub(super) struct VersionVisits(Versions);

#[derive(Clone)]
enum Versions {
    // Most packages resolve on the first release.
    One(Version, Visit),
    // Forks need an independent history only for packages they will modify.
    Many(Arc<FxHashMap<Version, Visit>>),
}

impl VersionVisits {
    fn new(version: &Version, visit: Visit) -> Self {
        Self(Versions::One(version.clone(), visit))
    }

    fn record(&mut self, version: &Version, visit: Visit) {
        match &mut self.0 {
            Versions::One(first, status) if *first == *version => {
                if visit == Visit::DependenciesAdded {
                    *status = visit;
                }
            }
            Versions::One(first, status) => {
                self.0 = Versions::Many(Arc::new(FxHashMap::from_iter([
                    (first.clone(), *status),
                    (version.clone(), visit),
                ])));
            }
            Versions::Many(versions) => {
                if visit == Visit::DependenciesAdded || !versions.contains_key(version) {
                    Arc::make_mut(versions).insert(version.clone(), visit);
                }
            }
        }
    }

    pub(super) fn count(&self) -> usize {
        match &self.0 {
            Versions::One(..) => 1,
            Versions::Many(versions) => versions.len(),
        }
    }

    pub(super) fn dependencies_added(&self, version: &Version) -> bool {
        match &self.0 {
            Versions::One(first, visit) => *visit == Visit::DependenciesAdded && first == version,
            Versions::Many(versions) => versions.get(version) == Some(&Visit::DependenciesAdded),
        }
    }
}

/// Versions tried within one fork. A failed attempt counts towards prefetch
/// but cannot take the decision-only fast path.
#[derive(Clone, Default)]
pub(super) struct VisitHistory(FxHashMap<Id<PubGrubPackage>, VersionVisits>);

impl VisitHistory {
    pub(super) fn get(&self, package: Id<PubGrubPackage>) -> Option<&VersionVisits> {
        self.0.get(&package)
    }

    pub(super) fn record(
        &mut self,
        package: Id<PubGrubPackage>,
        node: &PubGrubPackage,
        version: &Version,
        outcome: &ForkedDependencies,
    ) {
        let visit = match outcome {
            ForkedDependencies::Unforked(_) | ForkedDependencies::Forked { .. } => {
                Visit::DependenciesAdded
            }
            ForkedDependencies::Unavailable(_) | ForkedDependencies::RequiresPython(_) => {
                if base_name(node).is_none() {
                    return;
                }
                Visit::Tried
            }
        };
        match self.0.entry(package) {
            Entry::Vacant(entry) => {
                entry.insert(VersionVisits::new(version, visit));
            }
            Entry::Occupied(mut entry) => entry.get_mut().record(version, visit),
        }
    }

    pub(super) fn log_tried_versions<'a>(
        &self,
        package: impl Fn(Id<PubGrubPackage>) -> &'a PubGrubPackage,
    ) {
        let mut tried: Vec<_> = self
            .0
            .iter()
            .filter_map(|(&id, versions)| Some((base_name(package(id))?, versions.count())))
            .collect();
        let total: usize = tried.iter().map(|(_, count)| count).sum();
        tried.sort_unstable_by(|(p1, c1), (p2, c2)| c2.cmp(c1).then_with(|| p1.cmp(p2)));
        let counts = tried
            .iter()
            .map(|(package, count)| format!("{package} {count}"))
            .join(", ");
        debug!("Tried {total} versions: {counts}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retrying_unavailable_metadata_only_counts_once() {
        let one = "1".parse().expect("valid version");
        let same = "1.0".parse().expect("valid version");
        let mut versions = VersionVisits::new(&one, Visit::Tried);
        versions.record(&same, Visit::Tried);
        assert!(!versions.dependencies_added(&one));

        versions.record(&same, Visit::DependenciesAdded);
        assert!(versions.dependencies_added(&one));
        assert_eq!(versions.count(), 1);
    }

    #[test]
    fn forks_inherit_counts_without_sharing_subsequent_writes() {
        let one = "1".parse().expect("valid version");
        let two = "2".parse().expect("valid version");
        let mut parent = VersionVisits::new(&one, Visit::Tried);
        let before = parent.clone();
        parent.record(&two, Visit::DependenciesAdded);
        let mut child = parent.clone();
        child.record(&one, Visit::DependenciesAdded);
        parent.record(&"3".parse().expect("valid version"), Visit::Tried);

        assert_eq!(before.count(), 1);
        assert!(!before.dependencies_added(&two));
        assert_eq!(parent.count(), 3);
        assert!(!parent.dependencies_added(&one));
        assert_eq!(child.count(), 2);
        assert!(child.dependencies_added(&one));
        assert!(child.dependencies_added(&two));
    }
}
