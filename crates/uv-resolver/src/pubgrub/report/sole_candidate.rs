use std::ops::Bound;

use itertools::Itertools;
use pubgrub::{DerivationTree, External, Term, VersionSet};
use rustc_hash::FxHashMap;

use uv_configuration::PrereleaseMode;
use uv_distribution_types::{IndexLocations, RequiresPython};
use uv_pep440::{Version, VersionSpecifiers};

use super::wheel_source::wheel_source;
use super::{PubGrubReportFormatter, ReportDerived};
use crate::error::ErrorExternal;
use crate::fork_indexes::ForkIndexes;
use crate::fork_urls::ForkUrls;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::{KnownVersions, PackageSource, UnavailableReason, UnavailableVersion};
use crate::{Flexibility, Options};

/// The source and requirement behind a sole-version rejection.
#[derive(Debug)]
pub(crate) struct SoleCandidateContext<'a> {
    known_versions: &'a KnownVersions,
    fork_urls: &'a ForkUrls,
    fork_indexes: &'a ForkIndexes,
    options: &'a Options,
    multiple_indexes: bool,
    requests: &'a OriginalRequests,
}

impl<'a> SoleCandidateContext<'a> {
    pub(crate) fn new(
        known_versions: &'a KnownVersions,
        fork_urls: &'a ForkUrls,
        fork_indexes: &'a ForkIndexes,
        requests: &'a OriginalRequests,
        options: &'a Options,
        locations: &IndexLocations,
    ) -> Self {
        Self {
            known_versions,
            fork_urls,
            fork_indexes,
            options,
            multiple_indexes: locations.indexes().nth(1).is_some(),
            requests,
        }
    }
}

/// Capture effective requirements before simplification drops local-version or index bounds.
/// Identify dependencies by the same marker conditions, extras and groups as the
/// formatted proof. If several distinct ranges apply, decline to quote one.
#[derive(Debug, Default)]
pub(crate) struct OriginalRequests(
    FxHashMap<(PubGrubPackage, PubGrubPackage), Option<Range<Version>>>,
);

impl OriginalRequests {
    pub(crate) fn record(
        &mut self,
        mut parent: PubGrubPackage,
        mut package: PubGrubPackage,
        required: &Range<Version>,
        requires_python: &RequiresPython,
    ) {
        if !matches!(&*package, PubGrubPackageInner::Package { .. }) {
            return;
        }
        parent.simplify_markers(requires_python);
        package.simplify_markers(requires_python);
        self.0
            .entry((parent, package))
            .and_modify(|saved| {
                if saved.as_ref() != Some(required) {
                    *saved = None;
                }
            })
            .or_insert_with(|| {
                (!required.is_singleton_constraint() && required.iter().exactly_one().is_ok())
                    .then(|| required.clone())
            });
    }

    fn get(&self, parent: &PubGrubPackage, package: &PubGrubPackage) -> Option<&Range<Version>> {
        self.0.get(&(parent.clone(), package.clone()))?.as_ref()
    }
}

pub(super) struct CandidateExplanation {
    pub(super) message: String,
    /// Absent only if the message itself states the final root requirement.
    pub(super) next_step: Option<ErrorExternal>,
}

impl PubGrubReportFormatter<'_> {
    /// Join an availability fact and a rejection that together rule out one requirement.
    pub(super) fn explain_sole_candidate(
        &self,
        cause: &ReportDerived,
        next: &ErrorExternal,
        last_step: Option<&ReportDerived>,
    ) -> Option<CandidateExplanation> {
        let context = self.sole_candidates?;
        let External::FromDependencyOf(parent, parent_versions, package, reduced) = next else {
            return None;
        };
        let (version, reason) = sole_rejected_version(cause, package, reduced)?;
        let PubGrubPackageInner::Package { name, .. } = &**package else {
            return None;
        };
        if self.workspace_members.contains(name) || reason.is_exclude_newer() {
            return None;
        }
        // In explicit mode the spelling determines whether pre-releases are eligible.
        // For example, `>=1.dev0,<2.dev0` opts in, while the same range written as `==1.*` does not.
        if context.options.prerelease.mode(name) == PrereleaseMode::Explicit {
            return None;
        }
        // The request printed in the explanation must retain its bounds from before
        // simplification, including after a round trip through PEP 440 syntax.
        let requested = context.requests.get(parent, package)?;
        let projected = requested.without_local_version_sentinels();
        if !requested.contains(version)
            || reduced.iter().exactly_one().is_err()
            || requested.is_disjoint(reduced)
            || (*requested != Range::full()
                && Range::from(projected.to_string().parse::<VersionSpecifiers>().ok()?)
                    != *requested)
        {
            return None;
        }

        let request = self.dependency_range(package, &projected);
        let concludes_requirement = last_step.is_some_and(|step| {
            step.shared_id.is_none()
                && step.terms.len() == 1
                && matches!(step.terms.get(parent), Some(Term::Positive(_)))
        });
        let root_premise = (concludes_requirement
            && matches!(&**parent, PubGrubPackageInner::Root(None))
            && self.workspace_members.is_empty())
        .then(|| {
            // Both build isolation and venv seeding use fixed settings. Their
            // enclosing errors identify which operation introduced the requirement.
            if context.options.flexibility == Flexibility::Fixed {
                format!("{request} is required")
            } else {
                format!("You require {request}")
            }
        });
        let next_step = || {
            External::FromDependencyOf(
                parent.clone(),
                parent_versions.clone(),
                package.clone(),
                projected.clone(),
            )
        };

        if let Some((location, reason)) = self.direct_wheel_rejection(package, reason) {
            let premise = root_premise.or_else(|| {
                (concludes_requirement
                    && self.is_single_project_workspace_member(parent)
                    && parent.marker().is_true())
                .then(|| format!("Your project requires {request}"))
            });
            let (lead, next_step) = match premise {
                Some(premise) => (format!("{premise}, but the"), None),
                None => ("The".to_string(), Some(next_step())),
            };
            // Show the mismatch before the URL, which can be longer than a terminal line.
            let message = format!(
                "{lead} selected {name}=={version} wheel {reason}.\nThe wheel is at `{location}`."
            );
            return Some(CandidateExplanation { message, next_step });
        }

        let (source, neighbors) =
            self.availability(context, package, version, requested, reduced)?;
        let reason = self.format_version_reason(reason, false);
        if let Some(premise) = root_premise {
            let message = if *requested == Range::full() {
                format!(
                    "{premise}, but only {package}=={version} is available{source}, and it {reason}.{neighbors}"
                )
            } else {
                format!(
                    "{premise}, but the only available match{source}, {package}=={version}, {reason}.{neighbors}"
                )
            };
            return Some(CandidateExplanation {
                message,
                next_step: None,
            });
        }

        // The next line identifies who requires this range. Use the same bounds
        // in both lines, even if range simplification removed an unpublished endpoint.
        let message = if *requested == Range::full() {
            format!("Only {package}=={version} is available{source}, but it {reason}.{neighbors}")
        } else {
            format!(
                "For {request}, only version {version} is available{source}, but it {reason}.{neighbors}"
            )
        };
        Some(CandidateExplanation {
            message,
            next_step: Some(next_step()),
        })
    }

    pub(super) fn direct_wheel_rejection(
        &self,
        package: &PubGrubPackage,
        reason: &UnavailableVersion,
    ) -> Option<(String, String)> {
        let context = self.sole_candidates?;
        let PackageSource::Url(url) =
            PackageSource::from_fork(package, context.fork_urls, context.fork_indexes)
        else {
            return None;
        };
        let source = wheel_source(url)?;
        let reason = self.format_direct_wheel_reason(reason)?;
        Some((source, reason))
    }

    /// Verify uniqueness at the selected source. If there are other releases, report
    /// the nearest one on each side of the requested range.
    fn availability(
        &self,
        context: &SoleCandidateContext<'_>,
        package: &PubGrubPackage,
        version: &Version,
        requested: &Range<Version>,
        reduced: &Range<Version>,
    ) -> Option<(&'static str, String)> {
        let source =
            match PackageSource::from_fork(package, context.fork_urls, context.fork_indexes) {
                // A direct source identifies a distribution, not a list of releases.
                PackageSource::Url(_) => return None,
                PackageSource::Registry(Some(_)) => " on the specified index",
                PackageSource::Registry(None) if context.multiple_indexes => {
                    " from the sources uv searched"
                }
                PackageSource::Registry(None) => "",
            };

        // The encoded and reduced intervals overlap. If neither neighbor matches
        // either interval, no other known version (including installed ones) can match.
        let name = package.name_no_root()?;
        let (below, above) = context.known_versions.split_around(name, version)?;
        let lower = below.last();
        let upper = above.first();

        // Only name releases listed on this source.
        let listed = self.included_versions.get(name)?;
        if !listed.contains(version)
            || lower
                .into_iter()
                .chain(upper)
                .any(|v| requested.contains(v) || reduced.contains(v) || !listed.contains(v))
        {
            return None;
        }

        // A cutoff may hide a match or a closer neighbor.
        let bounds = (
            lower.map_or(Bound::Unbounded, Bound::Excluded),
            upper.map_or(Bound::Unbounded, Bound::Excluded),
        );
        let available = self.available_versions.get(name)?;
        if available.range::<Version, _>(bounds).any(|v| v != version) {
            return None;
        }

        // Show where the other releases fall without implying they're installable.
        let neighbors = match (lower, upper) {
            (None, None) => String::new(),
            (Some(lower), Some(upper)) => format!(
                "\nThe nearest versions uv found below and above that range are {lower} and {upper}."
            ),
            (Some(other), None) | (None, Some(other))
                if below.len() + above.len() == 1
                    && available.len() == 2
                    && available.contains(version)
                    && available.contains(other) =>
            {
                format!("\nThe only other version uv found, {other}, is outside that range.")
            }
            (Some(lower), None) => format!(
                "\nThe other versions uv found are all below that range. The nearest is {lower}."
            ),
            (None, Some(upper)) => format!(
                "\nThe other versions uv found are all above that range. The nearest is {upper}."
            ),
        };
        Some((source, neighbors))
    }
}

/// Find a single-version rejection that, together with an absence of versions,
/// covers the consumer's reduced requirement.
fn sole_rejected_version<'a>(
    cause: &'a ReportDerived,
    dependency: &PubGrubPackage,
    reduced: &Range<Version>,
) -> Option<(&'a Version, &'a UnavailableVersion)> {
    // A shared step needs a numbered explanation that supports all of its consumers.
    if cause.shared_id.is_some() || reduced.is_singleton_constraint() {
        return None;
    }
    let ((DerivationTree::External(External::NoVersions(package, missing)), rejection)
    | (rejection, DerivationTree::External(External::NoVersions(package, missing)))) =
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
    let version = rejected.as_singleton()?;
    // Projection can remove a match at an inclusive endpoint (e.g., 1+cpu from <=1).
    // Check coverage here and establish the sole match using the encoded request.
    if dependency != package || other != package || !reduced.subset_of(&missing.union(rejected)) {
        return None;
    }

    Some((version, reason))
}
