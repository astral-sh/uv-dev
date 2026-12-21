//! Recover a hint after an upgrade has lowered a locked version.
//!
//! A completed fork need not have selected the highest possible version.
//! An incoming requirement specific to that fork could have lowered it.
//! Before proposing it elsewhere, rule out every newer version for reasons
//! independent of those incoming requirements. File and metadata checks
//! during completion still have to establish that the proposed version
//! wins and produces a valid lock in each recipient.

use uv_platform_tags::{AbiTag, LanguageTag, PlatformTag};

use super::{
    FilePins, FxHashMap, Identifier, IndexUrl, InstalledPackagesProvider, Metadata,
    MetadataResponse, PackageName, Range, Requirement, RequirementSource, ResolverState, Version,
    VersionsResponse,
};
use crate::prioritized_distribution::CompatibleDist;
use crate::version_map::VersionMap;

#[derive(Default)]
pub(super) struct Maxima(FxHashMap<PackageName, Version>);

fn public_map<I: InstalledPackagesProvider, T>(
    state: &ResolverState<I>,
    name: &PackageName,
    check: impl FnOnce(&VersionMap) -> Option<T>,
) -> Option<T> {
    if Some(name) == state.workspace_members.first()
        || state.modifiers.is_excluded(name)
        || state.modifiers.has_scoped_package(name)
        || !state.installed_packages.get_packages(name).is_empty()
    {
        return None;
    }
    let response = state.index.implicit().get(name)?;
    let VersionsResponse::Found(maps) = response.as_ref() else {
        return None;
    };
    let [map] = maps.as_slice() else { return None };
    if map.local() || !matches!(map.index()?, IndexUrl::Pypi(_)) {
        return None;
    }
    check(map)
}

impl Maxima {
    pub(super) fn excludes(&self, name: &PackageName, version: &Version) -> bool {
        self.0.get(name).is_some_and(|maximum| version > maximum)
    }

    pub(super) fn prove<I: InstalledPackagesProvider>(
        &mut self,
        state: &ResolverState<I>,
        pins: &FilePins<'_>,
        selected: &Metadata,
        remaining: &mut usize,
    ) -> Option<()> {
        let Metadata { name, version, .. } = selected;
        public_map(state, name, |map| {
            let above = Range::strictly_higher_than(version.clone());
            for (newer, files) in map.iter(&above) {
                // Charge even versions that can be skipped without
                // materializing their files.
                *remaining = remaining.checked_sub(1)?;
                if !files.is_included() {
                    continue;
                }
                // Only use metadata already requested during ordinary
                // resolution, when there is no region-specific wheel choice.
                let (registration, _) = pins.metadata(name, newer)?;
                let files = files.prioritized_dist()?;
                let CompatibleDist::CompatibleWheel { wheel, .. } = files.get()? else {
                    return None;
                };
                if wheel.distribution_id() != *registration.id()
                    || wheel.filename.python_tags()
                        != [LanguageTag::Python {
                            major: 3,
                            minor: None,
                        }]
                    || wheel.filename.abi_tags() != [AbiTag::None]
                    || wheel.filename.platform_tags() != [PlatformTag::Any]
                    || wheel.file.requires_python.as_deref() != selected.requires_python.as_ref()
                    || files.built_dist()?.wheels.len() != 1
                {
                    return None;
                }
                let response = state.index.distributions().get(registration.id())?;
                let MetadataResponse::Found(archive) = response.as_ref() else {
                    return None;
                };
                let metadata = &archive.metadata;
                if &metadata.name != name
                    || &metadata.version != newer
                    || metadata.dynamic
                    || selected.dynamic
                    || metadata.requires_dist.len() != selected.requires_dist.len()
                    || metadata.requires_python != selected.requires_python
                    || metadata.provides_extra != selected.provides_extra
                    || metadata.dependency_groups != selected.dependency_groups
                {
                    return None;
                }
                // A rejected version could still cause a new marker split
                // if it added dependencies. Allow a change only in one
                // unconditional requirement on the same registry package.
                let mut changes = selected
                    .requires_dist
                    .iter()
                    .zip(&metadata.requires_dist)
                    .filter(|(before, after)| before != after);
                let (before, after) = changes.next()?;
                if before.name != after.name || changes.next().is_some() {
                    return None;
                }
                plain_range(before)?;
                let impossible = plain_range(after)?;
                public_map(state, &after.name, |children| {
                    // Include even versions that are yanked, have no compatible
                    // wheels or require a different Python version.
                    for (_, files) in children.iter(&impossible) {
                        *remaining = remaining.checked_sub(1)?;
                        if files.is_included() {
                            return None;
                        }
                    }
                    Some(())
                })?;
            }
            Some(())
        })?;
        self.0.insert(name.clone(), version.clone());
        Some(())
    }
}

fn plain_range(req: &Requirement) -> Option<Range<Version>> {
    if !req.marker.is_true() || !req.extras.is_empty() || !req.groups.is_empty() {
        return None;
    }
    match &req.source {
        RequirementSource::Registry {
            specifier,
            index: None,
            conflict: None,
        } => Some(Range::from(specifier.clone())),
        _ => None,
    }
}
