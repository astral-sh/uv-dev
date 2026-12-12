use std::sync::Arc;

use rustc_hash::FxHashMap;

use uv_configuration::DependencyModifierScope;
use uv_distribution_types::{Requirement, RequirementSource, ResolutionRecorder};
use uv_normalize::PackageName;
use uv_pep440::{Operator, Version};
use uv_pep508::MarkerTree;
use uv_pypi_types::ConflictItem;

use crate::universal_marker::UniversalMarker;
use crate::{DependencyMode, Manifest, ResolverEnvironment};

type YankPins = FxHashMap<PackageName, FxHashMap<Version, Vec<YankScope>>>;

#[derive(Debug)]
struct YankScope {
    marker: UniversalMarker,
    owner: Option<ConflictItem>,
}

impl YankScope {
    fn matches(&self, env: &ResolverEnvironment) -> bool {
        env.included_by_marker(self.marker.pep508())
            && self
                .owner
                .as_ref()
                .is_none_or(|owner| env.included_by_group(owner.as_ref()))
            && (!self.marker.has_conflict_marker()
                || env
                    .try_universal_markers()
                    .is_none_or(|fork| !fork.is_disjoint(self.marker)))
    }
}

/// A set of package versions that are permitted, even if they're marked as yanked by the
/// relevant index.
#[derive(Debug, Default, Clone)]
pub struct AllowedYanks {
    versions: Arc<YankPins>,
    recorder: Option<ResolutionRecorder>,
}

impl AllowedYanks {
    pub fn from_manifest(
        manifest: &Manifest,
        env: &ResolverEnvironment,
        dependencies: DependencyMode,
        python_marker: MarkerTree,
    ) -> Self {
        let mut versions = YankPins::default();
        let mut allow = |name: &PackageName,
                         version: &Version,
                         marker: MarkerTree,
                         owner: Option<ConflictItem>| {
            let marker = UniversalMarker::from_combined(marker.and(python_marker));
            if !marker.is_false() {
                versions
                    .entry(name.clone())
                    .or_default()
                    .entry(version.clone())
                    .or_default()
                    .push(YankScope { marker, owner });
            }
        };

        let specific = env.marker_environment().is_some();
        let mode = if specific {
            dependencies
        } else {
            DependencyMode::Direct
        };
        for requirement in manifest.candidate_selection_requirements(env, mode) {
            let Some(version) = exact_version(&requirement) else {
                continue;
            };
            if specific {
                allow(&requirement.name, version, MarkerTree::TRUE, None);
            } else {
                allow(
                    &requirement.name,
                    version,
                    requirement.marker.resolve_extras(std::iter::empty()),
                    requirement.scope.conflict_item(),
                );
            }
        }

        if !specific && dependencies.is_transitive() {
            for lookahead in &manifest.lookaheads {
                let package = lookahead.package();
                let scope = DependencyModifierScope::Package(package, lookahead.version());
                for (group, requirements) in lookahead.requirement_groups() {
                    for requirement in manifest.modifiers.apply(scope, requirements) {
                        let Some(version) = exact_version(&requirement) else {
                            continue;
                        };
                        let extras = lookahead.extras().iter().filter(|_| group.is_none());
                        for extra in std::iter::once(None).chain(extras.map(Some)) {
                            let marker = requirement
                                .marker
                                .for_dependency_extra(extra)
                                .resolve_extras(std::iter::empty());
                            if marker.is_false() {
                                continue;
                            }
                            let owner = match (group, extra) {
                                (Some(group), _) => {
                                    ConflictItem::from((package.clone(), group.clone()))
                                }
                                (None, Some(extra)) => {
                                    ConflictItem::from((package.clone(), extra.clone()))
                                }
                                (None, None) => ConflictItem::from(package.clone()),
                            };
                            allow(&requirement.name, version, marker, Some(owner));
                        }
                    }
                }
            }
        }

        for (name, version, marker) in manifest.preferences.yank_pins() {
            allow(name, version, marker.combined(), None);
        }

        Self {
            versions: Arc::new(versions),
            recorder: manifest.recorder.clone(),
        }
    }

    /// Record that yank policy was consulted for an artifact of this package.
    pub(crate) fn record(&self, package_name: &PackageName) {
        if let Some(recorder) = &self.recorder {
            recorder.candidate_policy(package_name);
        }
    }

    /// Return whether a pin allows this version in the current resolver fork, or in any fork
    /// when collecting hashes without a fork context.
    pub(crate) fn contains(
        &self,
        package_name: &PackageName,
        version: &Version,
        env: Option<&ResolverEnvironment>,
    ) -> bool {
        self.versions
            .get(package_name)
            .and_then(|versions| versions.get(version))
            .is_some_and(|scopes| {
                env.is_none_or(|env| scopes.iter().any(|scope| scope.matches(env)))
            })
    }
}

fn exact_version(requirement: &Requirement) -> Option<&Version> {
    let RequirementSource::Registry { specifier, .. } = &requirement.source else {
        return None;
    };
    let [specifier] = specifier.as_ref() else {
        return None;
    };
    matches!(specifier.operator(), Operator::Equal | Operator::ExactEqual)
        .then(|| specifier.version())
}
