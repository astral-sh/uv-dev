use pubgrub::{DerivationTree, External, Term, VersionSet};
use rustc_hash::FxHashSet;

use uv_normalize::PackageName;
use uv_pep440::Version;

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
        if *required != Range::full()
            || self.sole_candidates.bounded_dependencies.contains(name)
            || self.workspace_members.contains(name)
        {
            return None;
        }

        let (version, reason) = sole_rejected_version(cause, package, required)?;
        if reason.is_exclude_newer() {
            return None;
        }
        let source = match PackageSource::from_fork(package, self.fork_urls, self.fork_indexes) {
            PackageSource::Url(_) => return None,
            PackageSource::Registry(Some(_)) => " on the specified index",
            PackageSource::Registry(None) if self.index_locations.indexes().nth(1).is_some() => {
                " from the sources uv searched"
            }
            PackageSource::Registry(None) => "",
        };

        // Both the resolution and reporting cutoffs must include the release.
        if !self.sole_candidates.single_registry_listings.contains(name)
            || !self.available_versions.get(name)?.contains(version)
            || !self.included_versions.get(name)?.contains(version)
        {
            return None;
        }

        let reason = self.format_version_reason(reason, false);
        let includes_dependency = matches!(&**parent, PubGrubPackageInner::Root(None))
            && self.workspace_members.is_empty()
            && last_step.is_some_and(|step| {
                step.shared_id.is_none()
                    && step.terms.len() == 1
                    && matches!(step.terms.get(parent), Some(Term::Positive(_)))
            });
        let message = if includes_dependency {
            let premise = if self.options.flexibility == Flexibility::Fixed {
                // The enclosing build or venv error explains why this package is required.
                format!("{package} is required")
            } else {
                format!("You require {package}")
            };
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
