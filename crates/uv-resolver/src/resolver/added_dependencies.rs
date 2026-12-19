use indexmap::IndexMap;
use indexmap::map::{Entry, VacantEntry};
use pubgrub::Id;
use rustc_hash::FxBuildHasher;

use uv_pep440::Version;

use crate::pubgrub::PubGrubPackage;

type PackageId = Id<PubGrubPackage>;

/// Package/version pairs whose dependency edges have been added to PubGrub.
///
/// A solve often adds only one version of a package. Look that version up by
/// package ID, avoiding a set allocation per package and a version hash per
/// revisit. Additional versions share one overflow table across packages.
#[derive(Default)]
pub(super) struct AddedDependencies {
    first: IndexMap<PackageId, Version, FxBuildHasher>,
    more: IndexMap<(PackageId, Version), (), FxBuildHasher>,
}

/// Pending forks share prefixes of both tables. Since we solve depth-first and
/// only append within a branch, each pending prefix is still intact when the
/// time comes to restore that fork's incompatibility arena.
#[derive(Clone, Copy, Default)]
pub(super) struct DependencyCheckpoint {
    first: usize,
    more: usize,
}

impl AddedDependencies {
    pub(super) fn checkpoint(&self) -> DependencyCheckpoint {
        DependencyCheckpoint {
            first: self.first.len(),
            more: self.more.len(),
        }
    }

    pub(super) fn restore(&mut self, checkpoint: DependencyCheckpoint) {
        debug_assert!(checkpoint.first <= self.first.len());
        debug_assert!(checkpoint.more <= self.more.len());
        self.more.truncate(checkpoint.more);
        self.first.truncate(checkpoint.first);
    }

    /// Return a place to record the edges if the pair is new. An unavailable
    /// candidate can drop the vacant entry without changing either table.
    pub(super) fn vacant(
        &mut self,
        id: PackageId,
        version: &Version,
    ) -> Option<VacantDependency<'_>> {
        match self.first.entry(id) {
            Entry::Vacant(entry) => Some(VacantDependency::First(entry, version.clone())),
            Entry::Occupied(entry) if entry.get() == version => None,
            Entry::Occupied(_) => match self.more.entry((id, version.clone())) {
                Entry::Vacant(entry) => Some(VacantDependency::Additional(entry)),
                Entry::Occupied(_) => None,
            },
        }
    }
}

pub(super) enum VacantDependency<'a> {
    First(VacantEntry<'a, PackageId, Version>, Version),
    Additional(VacantEntry<'a, (PackageId, Version), ()>),
}

impl VacantDependency<'_> {
    pub(super) fn insert(self) {
        match self {
            Self::First(entry, version) => {
                entry.insert(version);
            }
            Self::Additional(entry) => {
                entry.insert(());
            }
        }
    }
}
