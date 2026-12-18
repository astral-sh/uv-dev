use std::fmt::Display;

use pubgrub::{DerivationTree, External, Term, VersionSet};
use rustc_hash::{FxHashMap, FxHashSet};

use uv_configuration::PrereleaseMode;
use uv_distribution_types::IndexMetadata;
use uv_normalize::PackageName;
use uv_pep440::{Version, VersionSpecifiers};

use super::{PubGrubReportFormatter, ReportDerived};
use crate::Flexibility;
use crate::error::{ErrorExternal, ErrorTree};
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::{PackageSource, UnavailableReason, UnavailableVersion};

#[derive(Debug, Default)]
pub(crate) struct SoleCandidateContext {
    /// Packages with any bounded request in the proof before simplification.
    pub(crate) bounded_dependencies: FxHashSet<PackageName>,
    /// Raw release counts for packages with one registry listing and no installed copy.
    pub(crate) registry_listing_sizes: FxHashMap<PackageName, usize>,
}

pub(super) struct CandidateExplanation {
    pub(super) message: String,
    /// Whether the message itself states who requires the rejected release.
    pub(super) includes_dependency: bool,
}

impl PubGrubReportFormatter<'_> {
    /// Return a sole-candidate explanation and the dependency to print if the message omits it.
    pub(super) fn explain_sole_candidate<'a>(
        &self,
        step: &'a ReportDerived,
        is_root: bool,
    ) -> Option<(&'a ErrorExternal, CandidateExplanation)> {
        let ((DerivationTree::External(edge @ External::FromDependencyOf(..)), cause)
        | (cause, DerivationTree::External(edge @ External::FromDependencyOf(..)))) =
            (step.cause1.as_ref(), step.cause2.as_ref())
        else {
            return None;
        };
        Some((
            edge,
            self.explain_rejected_requirement(step, is_root, edge, cause)?,
        ))
    }

    fn explain_rejected_requirement(
        &self,
        step: &ReportDerived,
        is_root: bool,
        edge: &ErrorExternal,
        cause: &ErrorTree,
    ) -> Option<CandidateExplanation> {
        let External::FromDependencyOf(parent, _, package, required) = edge else {
            return None;
        };
        let name = package.name_no_root()?;
        let (version, reason) = sole_rejected_version(cause, package, required)?;
        if reason.is_exclude_newer() || self.workspace_members.contains(name) {
            return None;
        }
        let unbounded =
            *required == Range::full() && !self.sole_candidates.bounded_dependencies.contains(name);
        let concludes_requirement = is_root
            && step.shared_id.is_none()
            && step.terms.len() == 1
            && matches!(step.terms.get(parent), Some(Term::Positive(_)));
        let root_dependency = concludes_requirement
            && matches!(&**parent, PubGrubPackageInner::Root(None))
            && self.workspace_members.is_empty();

        let index = match PackageSource::from_fork(package, self.fork_urls, self.fork_indexes) {
            PackageSource::Registry(index) => index,
            PackageSource::Url(url) => {
                // Keep the full proof for a wheel rejection with no availability premise.
                if !matches!(cause, DerivationTree::Derived(_)) {
                    return None;
                }
                // Leave extra and marker proxies in the full proof so it can name them.
                if !matches!(&**package, PubGrubPackageInner::Package { .. })
                    || (!unbounded && !self.can_quote_wheel_request(name, required, version))
                {
                    return None;
                }
                let (location, reason) = self.direct_wheel_rejection(url, reason)?;
                let request = self.dependency_range(package, required);
                let premise = if root_dependency {
                    Some(self.required_by_root(request))
                } else if concludes_requirement
                    && self.is_single_project_workspace_member(parent)
                    && parent.marker().is_true()
                {
                    Some(format!("Your project requires {request}"))
                } else {
                    None
                };
                let (lead, includes_dependency) = match premise {
                    Some(premise) => (format!("{premise}, but the"), true),
                    None => ("The".to_string(), false),
                };
                let message = format!(
                    "{lead} selected {name}=={version} wheel {reason}.\nThe wheel is at `{location}`."
                );
                return Some(CandidateExplanation {
                    message,
                    includes_dependency,
                });
            }
        };
        let &listing_size = self.sole_candidates.registry_listing_sizes.get(name)?;
        // Only name a release that survives the resolution cutoff.
        if !self.included_versions.get(name)?.contains(version) {
            return None;
        }
        if self.sole_candidates.bounded_dependencies.contains(name) {
            return self.explain_bounded_match(step, is_root, edge, version, reason, index);
        }
        if *required != Range::full() || listing_size != 1 {
            return None;
        }
        let source = self.registry_scope(index);

        let reason = self.format_version_reason(reason, false);
        let message = if root_dependency {
            let premise = self.required_by_root(package);
            format!(
                "{premise}, but only {package}=={version} is available{source}, and it {reason}."
            )
        } else {
            format!("Only {package}=={version} is available{source}, but it {reason}.")
        };
        Some(CandidateExplanation {
            message,
            includes_dependency: root_dependency,
        })
    }

    /// A listing can trim the endpoints, and explicit pre-release eligibility depends on
    /// the spelling. Without a listing, check the printed specifier against both
    /// the projected proof bounds and the wheel. For example, `<=1` admits `1+cpu`.
    fn can_quote_wheel_request(
        &self,
        name: &PackageName,
        required: &Range<Version>,
        version: &Version,
    ) -> bool {
        !self.included_versions.contains_key(name)
            && !required.is_singleton_constraint()
            && self.options.prerelease.mode(name) != PrereleaseMode::Explicit
            && required
                .to_string()
                .parse::<VersionSpecifiers>()
                .is_ok_and(|specifiers| {
                    let printed = Range::from(specifiers);
                    printed.contains(version)
                        && printed.without_local_version_sentinels() == *required
                })
    }

    pub(super) fn required_by_root(&self, request: impl Display) -> String {
        if self.options.flexibility == Flexibility::Fixed {
            // The enclosing build or venv error explains why this package is required.
            format!("{request} is required")
        } else {
            format!("You require {request}")
        }
    }

    pub(super) fn registry_scope(&self, index: Option<&IndexMetadata>) -> &'static str {
        match index {
            Some(_) => " on the specified index",
            None if self.index_locations.indexes().nth(1).is_some() => {
                " from the sources uv searched"
            }
            None => "",
        }
    }
}

/// Find the rejection and any availability fact that together rule out the reduced request.
fn sole_rejected_version<'a>(
    cause: &'a ErrorTree,
    dependency: &PubGrubPackage,
    reduced: &Range<Version>,
) -> Option<(&'a Version, &'a UnavailableVersion)> {
    let (rejection, missing) = match cause {
        DerivationTree::External(_) => (cause, None),
        DerivationTree::Derived(derived) => {
            // A shared step needs a numbered explanation that supports all of its consumers.
            if derived.shared_id.is_some() {
                return None;
            }
            let ((DerivationTree::External(External::NoVersions(package, missing)), rejection)
            | (rejection, DerivationTree::External(External::NoVersions(package, missing)))) =
                (derived.cause1.as_ref(), derived.cause2.as_ref())
            else {
                return None;
            };
            if package != dependency {
                return None;
            }
            (rejection, Some(missing))
        }
    };
    let DerivationTree::External(External::Custom(
        other,
        rejected,
        UnavailableReason::Version(reason),
    )) = rejection
    else {
        return None;
    };
    let version = rejected.as_singleton()?;
    // Projection can remove a match at an inclusive endpoint (e.g., 1+cpu from <=1).
    // Check coverage here and establish the sole match using the encoded request.
    let covered = match missing {
        Some(missing) => reduced.subset_of(&missing.union(rejected)),
        // A range reduced to the rejected version has no separate availability step.
        None => reduced == rejected,
    };
    if other != dependency || !covered {
        return None;
    }

    Some((version, reason))
}
