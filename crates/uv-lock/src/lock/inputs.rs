use std::collections::BTreeSet;
use std::mem;

use uv_configuration::{
    ExcludeDependency, NormalizedConstraints, Override, PackageOverride, PrereleaseMode,
    allows_yanked, specifier_opts_into_prereleases,
};
use uv_distribution_types::{Requirement, RequirementSource, ResolutionLookups, StaticMetadata};
use uv_normalize::PackageName;
use uv_preview::PreviewFeature;

use super::requirements::normalize_collection;
use super::{Lock, Package, Source};

impl Lock {
    /// Retain settings for locked packages and settings consulted during runtime resolution.
    ///
    /// Consulted settings can affect backtracking even when their packages are absent from the
    /// final graph. Retain complete parent scopes and metadata declarations for each relevant name.
    #[must_use]
    pub fn prune_unused(mut self, lookups: ResolutionLookups) -> Self {
        let filter = ManifestFilter::from_resolution(&self, lookups);
        self.manifest
            .constraints
            .retain(|entry| filter.includes_constraint(entry));
        self.manifest
            .overrides
            .retain(|entry| filter.includes_override(entry));
        self.manifest
            .excludes
            .retain(|entry| filter.includes_exclusion(entry));
        self.manifest
            .dependency_metadata
            .retain(|entry| filter.includes_metadata(entry));
        self.options.exclude_newer = self.options.exclude_newer.filter_packages(
            self.packages
                .iter()
                .map(Package::name)
                .chain(&filter.lookups.exclude_newer),
        );
        self
    }

    /// Omit redundant constraints before normalizing the remaining declarations.
    pub(super) fn prune_constraints(mut self) -> Self {
        let constraints = mem::take(&mut self.manifest.constraints);
        self.manifest.constraints = normalize_collection::<_, NormalizedConstraints>(
            constraints
                .into_iter()
                .filter(|constraint| !self.can_omit_constraint(constraint)),
            uv_preview::is_enabled(PreviewFeature::LockfileNormalization),
        );
        self
    }

    /// Exact pins and explicit prerelease specifiers can admit candidates before their parent
    /// is selected. An ordinary range only applies when resolving the parent's dependencies.
    fn affects_candidate_selection(
        &self,
        scope: &PackageOverride<Requirement>,
        lookups: &ResolutionLookups,
    ) -> bool {
        scope.dependencies.iter().any(|requirement| {
            if !self
                .packages_for_name(&requirement.name)
                .iter()
                .any(|package| matches!(package.id.source, Source::Registry(_)))
            {
                // Validation cannot reconstruct a registry lookup discarded during backtracking.
                // Keep the scope so a later edit introducing a pin or prerelease is noticed.
                return lookups.candidate_policy.contains(&requirement.name);
            }
            let RequirementSource::Registry { specifier, .. } = &requirement.source else {
                return false;
            };
            allows_yanked(specifier.iter()) || specifier.iter().any(specifier_opts_into_prereleases)
        })
    }

    /// Return whether a plain version bound is satisfied by every locked version.
    ///
    /// Source declarations remain recorded because they affect candidate eligibility. Under the
    /// explicit prerelease policy, an opt-in also remains recorded when a registry prerelease is
    /// locked. Check every version regardless of markers: an inapplicable bound that does not
    /// contain a locked version must be retained to avoid resolving unchanged inputs repeatedly.
    pub(super) fn can_omit_constraint(&self, constraint: &Requirement) -> bool {
        let RequirementSource::Registry {
            specifier,
            index: None,
            ..
        } = &constraint.source
        else {
            return false;
        };
        if specifier.is_empty() {
            return true;
        }
        let prerelease_opt_in = self.options.prerelease.mode(&constraint.name)
            == PrereleaseMode::Explicit
            && specifier.iter().any(specifier_opts_into_prereleases);
        self.packages_for_name(&constraint.name)
            .iter()
            .all(|package| {
                package.id.version.as_ref().is_some_and(|version| {
                    if prerelease_opt_in
                        && version.any_prerelease()
                        && let Source::Registry(_) = &package.id.source
                    {
                        return false;
                    }
                    specifier.contains(version)
                })
            })
    }
}

/// Names whose settings participate in lockfile retention or validation.
///
/// Locked packages always participate. Other names participate separately for each setting, based
/// on recorded lookups when writing a lock and retained declarations when validating it.
pub(super) struct ManifestFilter {
    packages: BTreeSet<PackageName>,
    lookups: ResolutionLookups,
}

impl ManifestFilter {
    /// Select locked packages and settings consulted during resolution, including backtracking.
    fn from_resolution(lock: &Lock, mut lookups: ResolutionLookups) -> Self {
        // Retain all scopes for a parent that affects candidate selection. A version-specific
        // scope or exclusion can suppress its contribution even if the parent never resolves.
        for entry in &lock.manifest.overrides {
            if let Override::Package(scope) = entry
                && lock.affects_candidate_selection(scope, &lookups)
            {
                lookups
                    .scoped_overrides
                    .insert(scope.package.name().clone());
                lookups
                    .scoped_exclusions
                    .insert(scope.package.name().clone());
            }
        }
        Self {
            packages: lock
                .packages
                .iter()
                .map(|package| package.name().clone())
                .collect(),
            lookups,
        }
    }

    /// Compare settings for locked packages and previously retained keys.
    ///
    /// New settings outside this set take effect when another change triggers resolution. Keeping
    /// retained keys ensures changes and removals invalidate the lock even for backtracked packages.
    pub(super) fn from_lock(lock: &Lock, overrides: &[Override<Requirement>]) -> Self {
        let mut filter = Self {
            packages: lock
                .packages
                .iter()
                .map(|package| package.name().clone())
                .collect(),
            lookups: ResolutionLookups {
                constraints: lock
                    .manifest
                    .constraints
                    .iter()
                    .map(|requirement| requirement.name.clone())
                    .collect(),
                dependency_metadata: lock
                    .manifest
                    .dependency_metadata
                    .iter()
                    .map(|entry| entry.name.clone())
                    .collect(),
                ..ResolutionLookups::default()
            },
        };
        if uv_preview::is_enabled(PreviewFeature::ResolutionInputs) {
            // A previously omitted range may now admit yanked releases or prereleases of a
            // locked child. Compare the incoming overrides for that parent as well.
            for entry in overrides {
                if let Override::Package(scope) = entry
                    && lock.affects_candidate_selection(scope, &filter.lookups)
                {
                    filter
                        .lookups
                        .scoped_overrides
                        .insert(scope.package.name().clone());
                }
            }
        }
        for entry in &lock.manifest.overrides {
            match entry {
                Override::Requirement(requirement) => {
                    filter.lookups.overrides.insert(requirement.name.clone());
                }
                Override::Package(scope) => {
                    filter
                        .lookups
                        .scoped_overrides
                        .insert(scope.package.name().clone());
                }
            }
        }
        for entry in &lock.manifest.excludes {
            match entry {
                ExcludeDependency::Dependency(name) => {
                    filter.lookups.exclusions.insert(name.clone());
                }
                ExcludeDependency::Package(scope) => {
                    filter
                        .lookups
                        .scoped_exclusions
                        .insert(scope.package().clone());
                }
            }
        }
        filter
    }

    pub(super) fn includes_constraint(&self, requirement: &Requirement) -> bool {
        self.packages.contains(&requirement.name)
            || self.lookups.constraints.contains(&requirement.name)
            || self.lookups.candidate_policy.contains(&requirement.name)
    }

    pub(super) fn includes_override(&self, entry: &Override<Requirement>) -> bool {
        match entry {
            Override::Requirement(requirement) => {
                self.packages.contains(&requirement.name)
                    || self.lookups.overrides.contains(&requirement.name)
                    || self.lookups.candidate_policy.contains(&requirement.name)
            }
            Override::Package(scope) => {
                self.packages.contains(scope.package.name())
                    || self.lookups.scoped_overrides.contains(scope.package.name())
            }
        }
    }

    pub(super) fn includes_exclusion(&self, entry: &ExcludeDependency) -> bool {
        match entry {
            ExcludeDependency::Dependency(name) => {
                self.packages.contains(name)
                    || self.lookups.exclusions.contains(name)
                    || self.lookups.candidate_policy.contains(name)
            }
            ExcludeDependency::Package(scope) => {
                self.packages.contains(scope.package())
                    || self.lookups.scoped_exclusions.contains(scope.package())
            }
        }
    }

    pub(super) fn includes_metadata(&self, entry: &StaticMetadata) -> bool {
        self.packages.contains(&entry.name)
            || self.lookups.dependency_metadata.contains(&entry.name)
    }
}
