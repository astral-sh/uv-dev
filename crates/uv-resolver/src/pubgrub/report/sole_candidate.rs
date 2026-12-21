use std::fmt::Display;

use pubgrub::{DerivationTree, External, Term, VersionSet};
use rustc_hash::FxHashSet;

use uv_distribution_types::IndexMetadata;
use uv_normalize::PackageName;
use uv_pep440::Version;

use super::{PubGrubReportFormatter, ReportDerived};
use crate::Flexibility;
use crate::error::{ErrorExternal, ErrorTree};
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
        let PackageSource::Registry(index) =
            PackageSource::from_fork(package, self.fork_urls, self.fork_indexes)
        else {
            return None;
        };

        if *required != Range::full()
            || self.sole_candidates.bounded_dependencies.contains(name)
            || !self.sole_candidates.single_registry_listings.contains(name)
        {
            return None;
        }
        // Only name a release that survives the resolution cutoff.
        if !self.included_versions.get(name)?.contains(version) {
            return None;
        }
        let source = self.registry_scope(index);

        let reason = self.format_version_reason(reason, false);
        let includes_dependency = matches!(&**parent, PubGrubPackageInner::Root(None))
            && self.workspace_members.is_empty()
            && is_root
            && step.shared_id.is_none()
            && step.terms.len() == 1
            && matches!(step.terms.get(parent), Some(Term::Positive(_)));
        let message = if includes_dependency {
            let premise = self.required_by_root(package);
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

    fn required_by_root(&self, request: impl Display) -> String {
        if self.options.flexibility == Flexibility::Fixed {
            // The enclosing build or venv error explains why this package is required.
            format!("{request} is required")
        } else {
            format!("You require {request}")
        }
    }

    fn registry_scope(&self, index: Option<&IndexMetadata>) -> &'static str {
        match index {
            Some(_) => " on the specified index",
            None if self.index_locations.indexes().nth(1).is_some() => {
                " from the sources uv searched"
            }
            None => "",
        }
    }
}

/// Find an unshared deduction that rules out the whole request with two facts.
fn sole_rejected_version<'a>(
    cause: &'a ErrorTree,
    dependency: &PubGrubPackage,
    reduced: &Range<Version>,
) -> Option<(&'a Version, &'a UnavailableVersion)> {
    let DerivationTree::Derived(derived) = cause else {
        return None;
    };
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
    let DerivationTree::External(External::Custom(
        other,
        rejected,
        UnavailableReason::Version(reason),
    )) = rejection
    else {
        return None;
    };
    let version = rejected.as_singleton()?;
    if other != dependency || !reduced.subset_of(&missing.union(rejected)) {
        return None;
    }

    Some((version, reason))
}
