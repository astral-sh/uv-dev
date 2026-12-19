use std::collections::hash_map::Entry;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use uv_distribution_types::RequirementSource;
use uv_pep508::MarkerTree;
use uv_pypi_types::{ConflictItem, Conflicts};

use super::{Kind, ResolverEnvironment};
use crate::resolver::Fork;
use crate::{DependencyMode, Manifest};

/// A source scoped to an extra can select a different distribution for a
/// dependency shared with the base project. Only combine registry resolves.
pub(in crate::resolver) fn can_combine(
    manifest: &Manifest,
    env: &ResolverEnvironment,
    mode: DependencyMode,
) -> bool {
    let Some(members) = &manifest.workspace_members else {
        return false;
    };
    members.len() == 1
        && manifest
            .candidate_selection_requirements(env, mode)
            .all(|req| match &req.source {
                RequirementSource::Registry { index, .. } => index.is_none(),
                RequirementSource::Directory { .. } => members.contains_key(&req.name),
                RequirementSource::GitDirectory { .. }
                | RequirementSource::GitPath { .. }
                | RequirementSource::Url { .. }
                | RequirementSource::Path { .. } => false,
            })
}

/// The two masks describe which extras and groups must be enabled or disabled.
/// Any remaining compatible extras are resolved together.
struct Region {
    markers: MarkerTree,
    include: u64,
    exclude: u64,
    keep: bool,
}

impl Region {
    fn from_fork(fork: &Fork, bits: &FxHashMap<&ConflictItem, u64>) -> Option<Self> {
        let Kind::Universal {
            markers,
            include,
            exclude,
            ..
        } = &fork.env.kind
        else {
            return None;
        };
        let add = |mask, item: &ConflictItem| Some(mask | *bits.get(item)?);
        Some(Self {
            markers: *markers,
            include: include.iter().try_fold(0, add)?,
            exclude: exclude.iter().try_fold(0, add)?,
            keep: true,
        })
    }
}

/// Resolve compatible extras together when they have identical conflicts.
///
/// For example, if `a` and `b` conflict with the same groups, we can combine
/// two root forks that both require `a` and differ only in whether they include
/// or exclude `b`. Keep the dependencies of the fork with both extras. A
/// selection that enables neither extra stays in its own region.
pub(in crate::resolver) fn combine(forks: &mut Vec<Fork>, conflicts: &Conflicts) {
    if forks.len() < 2 {
        return;
    }

    // Give each item one bit. Keep the existing forks for larger manifests.
    let mut bits = FxHashMap::default();
    let mut neighbors = Vec::new();
    for set in conflicts.iter() {
        let mut mask = 0;
        for item in set.iter() {
            mask |= match bits.entry(item) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    if neighbors.len() == u64::BITS as usize {
                        return;
                    }
                    let bit = entry.insert(1u64 << neighbors.len());
                    neighbors.push(0);
                    *bit
                }
            };
        }
        for item in set.iter() {
            let bit = bits[item];
            neighbors[bit.trailing_zeros() as usize] |= mask ^ bit;
        }
    }
    let mut classes = FxHashMap::default();
    for (i, adjacent) in neighbors.iter().enumerate() {
        *classes.entry(adjacent).or_insert(0u64) |= 1 << i;
    }
    if classes.len() == neighbors.len() {
        return;
    }

    let Some(mut regions) = forks
        .iter()
        .map(|f| Region::from_fork(f, &bits))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let mut excluded = FxHashMap::default();
    for (i, adjacent) in neighbors.iter().enumerate() {
        let bit = 1 << i;
        let compatible = classes[adjacent] ^ bit;
        if compatible == 0 {
            continue;
        }
        excluded.clear();
        for (j, r) in regions.iter().enumerate() {
            if r.keep && r.exclude & bit != 0 && r.include & compatible != 0 {
                excluded.insert((r.markers, r.include, r.exclude ^ bit), j);
            }
        }
        for j in 0..regions.len() {
            let r = &mut regions[j];
            if r.keep && r.include & bit != 0 {
                let key = (r.markers, r.include ^ bit, r.exclude);
                if let Some(other) = excluded.remove(&key) {
                    r.include ^= bit;
                    regions[other].keep = false;
                }
            }
        }
    }

    // Retain the more inclusive fork in its original position. Its environment
    // now covers both inputs, and its dependency list already includes both.
    let mut regions = regions.into_iter();
    forks.retain_mut(|fork| {
        let r = regions.next().expect("one region per fork");
        if r.keep
            && let Kind::Universal { include, .. } = &mut fork.env.kind
            && include.len() != r.include.count_ones() as usize
        {
            Arc::make_mut(include).retain(|item| bits[item] & r.include != 0);
        }
        r.keep
    });
}
