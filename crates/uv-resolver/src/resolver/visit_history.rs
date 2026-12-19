use indexmap::{Equivalent, IndexMap};
use itertools::Itertools;
use pubgrub::Id;
use rustc_hash::FxBuildHasher;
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

type PackageId = Id<PubGrubPackage>;

#[derive(Clone, Copy)]
enum Slot {
    First(usize),
    Later(usize),
}

struct FirstVisit {
    version: Version,
    visit: Visit,
    count: usize,
}

/// Positions in the insertion-ordered tables and the promotion log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct VisitCheckpoint {
    packages: usize,
    later_versions: usize,
    promotions: usize,
}

#[derive(Hash, PartialEq, Eq)]
struct LaterVersion<V> {
    package_slot: usize,
    version: V,
}

impl Equivalent<LaterVersion<Version>> for LaterVersion<&Version> {
    fn equivalent(&self, key: &LaterVersion<Version>) -> bool {
        self.package_slot == key.package_slot && *self.version == key.version
    }
}

/// One version history for the depth-first traversal of the pending forks.
///
/// Both tables are append-only until the solver completes a fork. Most
/// packages only use the first table. The second stores every further
/// version, without allocating a separate hash table per package.
///
/// Only a change from tried to dependencies-added can modify an existing
/// version's status. Log that change if a pending fork may need the old status.
#[derive(Default)]
pub(super) struct VisitHistory {
    first: IndexMap<PackageId, FirstVisit, FxBuildHasher>,
    later: IndexMap<LaterVersion<Version>, Visit, FxBuildHasher>,
    promotions: Vec<Slot>,
    pending: VisitCheckpoint,
    /// Exclusive upper bound on later versions that extended a protected package.
    protected_end: usize,
}

impl VisitHistory {
    pub(super) fn checkpoint(&self) -> VisitCheckpoint {
        VisitCheckpoint {
            packages: self.first.len(),
            later_versions: self.later.len(),
            promotions: self.promotions.len(),
        }
    }

    /// Older pending checkpoints are prefixes of the next one.
    pub(super) fn protect(&mut self, current: VisitCheckpoint, next: Option<VisitCheckpoint>) {
        debug_assert_eq!(self.checkpoint(), current);
        self.pending = next.unwrap_or_default();
    }

    /// Restore promotions before discarding versions, since a nested split
    /// can have protected slots that are absent at this older checkpoint.
    pub(super) fn rewind(&mut self, checkpoint: VisitCheckpoint) {
        while self.promotions.len() > checkpoint.promotions {
            let slot = self.promotions.pop().expect("promotion exists");
            *self.visit_mut(slot) = Visit::Tried;
        }
        self.first.truncate(checkpoint.packages);
        let keep = checkpoint.later_versions;
        if keep < self.protected_end && checkpoint.packages != 0 {
            for (version, _) in &self.later[keep..self.protected_end] {
                if version.package_slot < checkpoint.packages {
                    self.first[version.package_slot].count -= 1;
                }
            }
        }
        // Clamping retains an upper bound for older checkpoints, even when
        // rewinding past several completed splits at once.
        self.protected_end = self.protected_end.min(keep);
        self.later.truncate(keep);
    }

    fn visit_mut(&mut self, slot: Slot) -> &mut Visit {
        match slot {
            Slot::First(i) => &mut self.first[i].visit,
            Slot::Later(i) => &mut self.later[i],
        }
    }

    fn promote(&mut self, slot: Slot) {
        let protected = match slot {
            Slot::First(i) => i < self.pending.packages,
            Slot::Later(i) => i < self.pending.later_versions,
        };
        if protected {
            self.promotions.push(slot);
        }
        *self.visit_mut(slot) = Visit::DependenciesAdded;
    }

    pub(super) fn entry(&mut self, id: PackageId, version: Version) -> CandidateVisit<'_> {
        let (location, count) = if let Some((i, _, first)) = self.first.get_full(&id) {
            let key = LaterVersion {
                package_slot: i,
                version: &version,
            };
            let location = if first.version == version {
                Location::Existing(Slot::First(i), first.visit)
            } else if first.count > 1
                && let Some((j, _, &visit)) = self.later.get_full(&key)
            {
                Location::Existing(Slot::Later(j), visit)
            } else {
                Location::NewVersion(i)
            };
            (location, first.count)
        } else {
            (Location::NewPackage(id), 0)
        };
        CandidateVisit {
            history: self,
            version,
            location,
            count,
        }
    }

    pub(super) fn log_tried_versions<'a>(
        &self,
        package: impl Fn(Id<PubGrubPackage>) -> &'a PubGrubPackage,
    ) {
        let mut tried: Vec<_> = self
            .first
            .iter()
            .filter_map(|(&id, versions)| Some((base_name(package(id))?, versions.count)))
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

enum Location {
    NewPackage(PackageId),
    NewVersion(usize),
    Existing(Slot, Visit),
}

/// Keep the history borrowed so the slot stays valid until the choice is recorded.
pub(super) struct CandidateVisit<'a> {
    history: &'a mut VisitHistory,
    version: Version,
    location: Location,
    count: usize,
}

impl CandidateVisit<'_> {
    pub(super) fn version(&self) -> &Version {
        &self.version
    }

    pub(super) fn into_version(self) -> Version {
        self.version
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }

    pub(super) fn dependencies_added(&self) -> bool {
        matches!(self.location, Location::Existing(_, Visit::DependenciesAdded))
    }

    pub(super) fn record(self, node: &PubGrubPackage, outcome: &ForkedDependencies) -> Version {
        let visit = match outcome {
            ForkedDependencies::Unforked(_) | ForkedDependencies::Forked { .. } => {
                Visit::DependenciesAdded
            }
            ForkedDependencies::Unavailable(_) | ForkedDependencies::RequiresPython(_) => {
                if base_name(node).is_none() {
                    return self.version;
                }
                Visit::Tried
            }
        };
        self.commit(visit)
    }

    fn commit(self, visit: Visit) -> Version {
        match self.location {
            Location::NewPackage(id) => {
                self.history.first.insert(
                    id,
                    FirstVisit {
                        version: self.version.clone(),
                        visit,
                        count: 1,
                    },
                );
            }
            Location::NewVersion(package_slot) => {
                self.history.later.insert(
                    LaterVersion {
                        package_slot,
                        version: self.version.clone(),
                    },
                    visit,
                );
                self.history.first[package_slot].count += 1;
                if package_slot < self.history.pending.packages {
                    self.history.protected_end = self.history.later.len();
                }
            }
            Location::Existing(slot, Visit::Tried) if visit == Visit::DependenciesAdded => {
                self.history.promote(slot);
            }
            Location::Existing(..) => {}
        }
        self.version
    }
}

#[cfg(test)]
mod tests {
    use pubgrub::State;

    use super::*;
    use crate::dependency_provider::UvDependencyProvider;

    fn package(name: &str) -> PubGrubPackage {
        PubGrubPackage::base(name.parse().expect("valid package name"))
    }

    fn v(label: &str) -> Version {
        label.parse().expect("valid version")
    }

    #[test]
    fn nested_forks_undo_only_edits_to_inherited_releases() {
        let mut solver = State::<UvDependencyProvider>::init(package("root"), v("1"));
        let a = solver.package_store.alloc(package("a"));
        let b = solver.package_store.alloc(package("b"));
        let mut history = VisitHistory::default();
        history.entry(a, v("1")).commit(Visit::Tried);
        history.entry(a, v("2")).commit(Visit::Tried);
        let outer = history.checkpoint();

        history.protect(outer, Some(outer));
        history.entry(a, v("1.0")).commit(Visit::DependenciesAdded);
        history.entry(a, v("3")).commit(Visit::Tried);
        history.entry(b, v("1")).commit(Visit::Tried);
        let inner = history.checkpoint();

        history.protect(inner, Some(inner));
        history.entry(b, v("1")).commit(Visit::DependenciesAdded);
        history.entry(b, v("2")).commit(Visit::DependenciesAdded);
        history.entry(a, v("2")).commit(Visit::DependenciesAdded);
        history.rewind(inner);

        history.protect(inner, Some(outer));
        assert!(history.entry(a, v("1")).dependencies_added());
        assert!(!history.entry(a, v("2")).dependencies_added());
        assert!(!history.entry(b, v("1")).dependencies_added());
        assert_eq!(history.entry(b, v("1")).count(), 1);

        // Only the outer sibling remains. Release 2 is protected, but
        // release 3 and package b will disappear altogether on rewind.
        for (package, version) in [(a, "2"), (a, "3"), (b, "1")] {
            history
                .entry(package, v(version))
                .commit(Visit::DependenciesAdded);
        }
        assert_eq!(history.promotions.len(), 2);
        history.rewind(outer);

        history.protect(outer, None);
        assert_eq!(history.entry(b, v("1")).count(), 0);
        assert_eq!(history.entry(a, v("1")).count(), 2);
        for version in ["1", "2", "3"] {
            assert!(!history.entry(a, v(version)).dependencies_added());
        }
    }

    #[test]
    fn sibling_can_reuse_id_and_overflow_slot() {
        let mut left = State::<UvDependencyProvider>::init(package("root"), v("1"));
        let mut right = left.clone();
        let a = left.package_store.alloc(package("a"));
        let b = right.package_store.alloc(package("b"));
        assert_eq!(a, b);

        let mut history = VisitHistory::default();
        let mark = history.checkpoint();
        history.protect(mark, Some(mark));
        for version in ["1", "2"] {
            history
                .entry(a, v(version))
                .commit(Visit::DependenciesAdded);
        }
        history.rewind(mark);

        history.protect(mark, None);
        for version in ["1", "2"] {
            let candidate = history.entry(b, v(version));
            assert!(!candidate.dependencies_added());
            candidate.commit(Visit::Tried);
        }
        assert_eq!(history.entry(b, v("2")).count(), 2);
    }
}
