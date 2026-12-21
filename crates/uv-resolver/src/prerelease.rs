use std::borrow::Cow;

use rustc_hash::FxHashMap;
use uv_configuration::{Prerelease, PrereleaseMode, specifier_opts_into_prereleases};
use uv_distribution_types::{Requirement, RequirementSource};
use uv_normalize::PackageName;
use uv_pep508::{
    MarkerTree,
    marker::local::{Arena, Marker},
};

use crate::resolver::ForkSet;
use crate::{DependencyMode, Manifest, ResolverEnvironment};

/// Like [`PrereleaseMode`], but with any additional information required to select a candidate,
/// like the set of direct dependencies.
#[derive(Debug, Clone)]
pub(crate) struct PrereleaseStrategy {
    default: PrereleasePolicy,
    package: FxHashMap<PackageName, PrereleasePolicy>,
}

#[derive(Debug, Clone)]
enum PrereleasePolicy {
    /// Disallow all pre-release versions.
    Disallow,

    /// Allow all pre-release versions.
    Allow,

    /// Prefer stable versions, falling back to pre-release versions when necessary.
    IfNecessary,

    /// Prefer stable versions for first-party packages with explicit pre-release specifiers,
    /// falling back to pre-release versions when necessary. Disallow pre-release versions for all
    /// other packages.
    Explicit(ForkSet),
}

impl PrereleaseStrategy {
    #[allow(deprecated)]
    pub(crate) fn from_prerelease(
        prerelease: &Prerelease,
        manifest: &Manifest,
        env: &ResolverEnvironment,
        dependencies: DependencyMode,
    ) -> Self {
        Self {
            default: Self::policy(prerelease.global, manifest, env, dependencies),
            package: prerelease
                .package
                .iter()
                .map(|(name, mode)| {
                    (
                        name.clone(),
                        Self::policy(*mode, manifest, env, dependencies),
                    )
                })
                .collect(),
        }
    }

    #[allow(deprecated)]
    fn policy(
        mode: PrereleaseMode,
        manifest: &Manifest,
        env: &ResolverEnvironment,
        dependencies: DependencyMode,
    ) -> PrereleasePolicy {
        match mode {
            PrereleaseMode::Disallow => PrereleasePolicy::Disallow,
            PrereleaseMode::Allow => PrereleasePolicy::Allow,
            PrereleaseMode::IfNecessary | PrereleaseMode::IfNecessaryOrExplicit => {
                PrereleasePolicy::IfNecessary
            }
            PrereleaseMode::Explicit => PrereleasePolicy::Explicit(Self::explicit_packages(
                manifest.candidate_selection_requirements(env, dependencies),
            )),
        }
    }

    fn explicit_packages<'a>(requirements: impl Iterator<Item = Cow<'a, Requirement>>) -> ForkSet {
        let mut packages = ForkSet::default();
        for requirement in requirements {
            let RequirementSource::Registry { specifier, .. } = &requirement.source else {
                continue;
            };

            if specifier.iter().any(specifier_opts_into_prereleases) {
                packages.add(&requirement, ());
            }
        }
        packages
    }

    /// Return a sufficient region for using a pre-release preference.
    ///
    /// Every nonempty fork contained in this region uses the returned mode,
    /// even after further splitting. With explicit opt-in, each such fork
    /// still intersects some enabling requirement.
    pub(crate) fn permission<'id>(
        &self,
        name: &PackageName,
        arena: &Arena<'id>,
    ) -> Option<(PrereleaseSelection, Marker<'id>)> {
        let all = arena.import(MarkerTree::TRUE);
        match self.package.get(name).unwrap_or(&self.default) {
            PrereleasePolicy::Disallow => None,
            PrereleasePolicy::Allow => Some((PrereleaseSelection::Allow, all)),
            PrereleasePolicy::IfNecessary => Some((PrereleaseSelection::PreferStable, all)),
            PrereleasePolicy::Explicit(packages) => {
                // One enabling requirement suffices for forks contained in its marker.
                // Other forks can use the ordinary policy check without constructing
                // a union of all explicit opt-ins.
                let marker = packages.unscoped_markers(name).next()?;
                Some((PrereleaseSelection::PreferStable, arena.import(marker)))
            }
        }
    }

    /// Returns the pre-release candidate selection policy for a package.
    ///
    /// Pre-releases remain in the candidate universe but, unless they are globally allowed, are
    /// considered only after stable candidates. Keeping the candidate universe fixed is required
    /// for PubGrub's learned incompatibilities to remain valid.
    pub(crate) fn selection(
        &self,
        package_name: &PackageName,
        env: &ResolverEnvironment,
    ) -> PrereleaseSelection {
        match self.package.get(package_name).unwrap_or(&self.default) {
            PrereleasePolicy::Disallow => PrereleaseSelection::Disallow,
            PrereleasePolicy::Allow => PrereleaseSelection::Allow,
            PrereleasePolicy::IfNecessary => PrereleaseSelection::PreferStable,
            PrereleasePolicy::Explicit(packages) => {
                if packages.contains(package_name, env) {
                    PrereleaseSelection::PreferStable
                } else {
                    PrereleaseSelection::Disallow
                }
            }
        }
    }
}

/// How pre-release candidates participate in version selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrereleaseSelection {
    /// Do not consider pre-release candidates.
    Disallow,
    /// Consider stable and pre-release candidates in normal version order.
    Allow,
    /// Prefer stable candidates, falling back to pre-releases only after stable candidates are
    /// exhausted.
    PreferStable,
}

#[cfg(test)]
mod tests {
    use super::{PrereleasePolicy, PrereleaseSelection, PrereleaseStrategy};
    use rustc_hash::FxHashMap;
    use std::borrow::Cow;
    use uv_distribution_types::Requirement;
    use uv_normalize::PackageName;
    use uv_pep508::marker::local::scope;
    use uv_pypi_types::VerbatimParsedUrl;

    #[test]
    fn permission_under_further_splits() {
        let requirements = [
            "example>=2a1; python_version < '3.12'",
            "example>=2a1; sys_platform != 'linux'",
            "example>=1",
            "other>=2a1",
        ]
        .into_iter()
        .map(|s| {
            let req = s
                .parse::<uv_pep508::Requirement<VerbatimParsedUrl>>()
                .unwrap();
            Cow::Owned(Requirement::from(req))
        });
        let name: PackageName = "example".parse().unwrap();
        let mut package = FxHashMap::default();
        package.insert(
            name.clone(),
            PrereleasePolicy::Explicit(PrereleaseStrategy::explicit_packages(requirements)),
        );
        let strategy = PrereleaseStrategy {
            default: PrereleasePolicy::Allow,
            package,
        };
        scope(|arena| {
            let (mode, allowed) = strategy.permission(&name, &arena).unwrap();
            assert_eq!(mode, PrereleaseSelection::PreferStable);
            let newer = arena.import("python_version >= '3.12'".parse().unwrap());
            let linux = arena.import("sys_platform == 'linux'".parse().unwrap());
            assert!(arena.is_disjoint(newer.negate(), allowed.negate()));
            assert!(arena.is_disjoint(linux.negate(), allowed.negate()));
            // The inherited Python fork intersects both the enabling
            // requirement and a Linux region without permission.
            assert!(!arena.is_disjoint(newer, allowed));
            assert!(!arena.is_disjoint(newer, allowed.negate()));
            assert!(arena.is_disjoint(arena.and(newer, linux), allowed));
        });
    }
}
