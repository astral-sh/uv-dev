use pubgrub::{DerivationTree, External, Term, VersionSet};
use rustc_hash::FxHashSet;

use uv_configuration::PrereleaseMode;
use uv_normalize::PackageName;
use uv_pep440::{Version, VersionSpecifiers};

use super::{PubGrubReportFormatter, ReportDerived};
use crate::Flexibility;
use crate::error::ErrorExternal;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::{PackageSource, UnavailableReason, UnavailableVersion};

#[derive(Debug, Default)]
pub(crate) struct SoleCandidateContext {
    /// Packages with any bounded request in the proof before simplification.
    pub(crate) bounded_dependencies: FxHashSet<PackageName>,
    /// Packages with a single version on one registry and no installed copy.
    pub(crate) single_registry_listings: FxHashSet<PackageName>,
}

pub(super) struct CandidateExplanation {
    pub(super) message: String,
    /// Whether the message itself states who requires the rejected release.
    pub(super) includes_dependency: bool,
}

impl PubGrubReportFormatter<'_> {
    /// Join an availability fact and a rejection that together rule out one requirement.
    pub(super) fn explain_sole_candidate(
        &self,
        cause: &ReportDerived,
        next: &ErrorExternal,
        last_step: Option<&ReportDerived>,
    ) -> Option<CandidateExplanation> {
        let External::FromDependencyOf(parent, _, package, required) = next else {
            return None;
        };
        let name = package.name_no_root()?;
        if self.workspace_members.contains(name) {
            return None;
        }

        let (version, reason) = sole_rejected_version(cause, package, required)?;
        if reason.is_exclude_newer() {
            return None;
        }
        let unbounded =
            *required == Range::full() && !self.sole_candidates.bounded_dependencies.contains(name);
        let concludes_requirement = last_step.is_some_and(|step| {
            step.shared_id.is_none()
                && step.terms.len() == 1
                && matches!(step.terms.get(parent), Some(Term::Positive(_)))
        });
        let request = self.dependency_range(package, required);
        let root_premise = (concludes_requirement
            && matches!(&**parent, PubGrubPackageInner::Root(None))
            && self.workspace_members.is_empty())
        .then(|| {
            // The enclosing build or venv error explains why this package is required.
            if self.options.flexibility == Flexibility::Fixed {
                format!("{request} is required")
            } else {
                format!("You require {request}")
            }
        });
        let source = match PackageSource::from_fork(package, self.fork_urls, self.fork_indexes) {
            PackageSource::Url(url) => {
                // Leave extra and marker proxies in the full proof so it can name them.
                if !matches!(&**package, PubGrubPackageInner::Package { .. })
                    || (!unbounded && !self.can_quote_wheel_request(name, required, version))
                {
                    return None;
                }
                let (location, reason) = self.direct_wheel_rejection(url, reason)?;
                let premise = root_premise.or_else(|| {
                    (concludes_requirement
                        && self.is_single_project_workspace_member(parent)
                        && parent.marker().is_true())
                    .then(|| format!("Your project requires {request}"))
                });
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
            PackageSource::Registry(Some(_)) => " on the specified index",
            PackageSource::Registry(None) if self.index_locations.indexes().nth(1).is_some() => {
                " from the sources uv searched"
            }
            PackageSource::Registry(None) => "",
        };

        // Both the resolution and reporting cutoffs must include the release.
        if !unbounded
            || !self.sole_candidates.single_registry_listings.contains(name)
            || !self.available_versions.get(name)?.contains(version)
            || !self.included_versions.get(name)?.contains(version)
        {
            return None;
        }

        let reason = self.format_version_reason(reason, false);
        let includes_dependency = root_premise.is_some();
        let message = if let Some(premise) = root_premise {
            format!(
                "{premise}, but only {package}=={version} is available{source}, and it {reason}."
            )
        } else {
            format!("Only {package}=={version} is available{source}, but it {reason}.")
        };
        Some(CandidateExplanation {
            message,
            includes_dependency,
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
}

/// Find an unshared deduction that rules out the whole request with two facts.
fn sole_rejected_version<'a>(
    cause: &'a ReportDerived,
    package: &PubGrubPackage,
    required: &Range<Version>,
) -> Option<(&'a Version, &'a UnavailableVersion)> {
    // Shared deductions need numbered explanations for their other consumers.
    if cause.shared_id.is_some() {
        return None;
    }
    let ((DerivationTree::External(External::NoVersions(absent, missing)), rejection)
    | (rejection, DerivationTree::External(External::NoVersions(absent, missing)))) =
        (cause.cause1.as_ref(), cause.cause2.as_ref())
    else {
        return None;
    };
    let DerivationTree::External(External::Custom(
        other,
        rejected,
        UnavailableReason::Version(reason),
    )) = rejection
    else {
        return None;
    };
    if absent != package || other != package || !required.subset_of(&missing.union(rejected)) {
        return None;
    }
    Some((rejected.as_singleton()?, reason))
}
