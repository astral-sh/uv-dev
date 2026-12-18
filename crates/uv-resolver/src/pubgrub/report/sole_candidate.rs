use std::ops::Bound;
use std::sync::Arc;

use itertools::Itertools;
use pubgrub::{DerivationTree, External, Term};
use rustc_hash::FxHashMap;

use uv_configuration::IndexStrategy;
use uv_distribution_types::IndexLocations;
use uv_normalize::PackageName;
use uv_pep440::{Version, VersionSpecifiers};
use uv_pypi_types::ParsedUrl;

use super::{PubGrubReportFormatter, ReportDerived};
use crate::error::ErrorExternal;
use crate::fork_indexes::ForkIndexes;
use crate::fork_urls::ForkUrls;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::{UnavailableReason, UnavailableVersion};
use crate::{Flexibility, Options};

/// The source and requirement behind a sole-version rejection.
#[derive(Debug)]
pub(crate) struct SoleCandidateContext<'a> {
    known_versions: &'a FxHashMap<PackageName, Arc<[Version]>>,
    fork_urls: &'a ForkUrls,
    fork_indexes: &'a ForkIndexes,
    build_isolation: bool,
    first_of_multiple_indexes: bool,
    requests: FxHashMap<(PubGrubPackage, PubGrubPackage), Option<Range<Version>>>,
}

impl<'a> SoleCandidateContext<'a> {
    pub(crate) fn new(
        known_versions: &'a FxHashMap<PackageName, Arc<[Version]>>,
        fork_urls: &'a ForkUrls,
        fork_indexes: &'a ForkIndexes,
        options: &Options,
        locations: &IndexLocations,
    ) -> Self {
        Self {
            known_versions,
            fork_urls,
            fork_indexes,
            build_isolation: options.flexibility == Flexibility::Fixed,
            first_of_multiple_indexes: options.index_strategy == IndexStrategy::FirstIndex
                && locations.indexes().nth(1).is_some(),
            requests: FxHashMap::default(),
        }
    }

    /// A bound can disappear when no listed version would violate it.
    /// Only abbreviate unpinned, contiguous requests that agree across the dependent's releases.
    pub(crate) fn record_request(
        &mut self,
        parent: &PubGrubPackage,
        dependency: &PubGrubPackage,
        required: &Range<Version>,
    ) {
        self.requests
            .entry((parent.clone(), dependency.clone()))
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
        // The request printed in the explanation must retain its bounds from before
        // simplification, including after a round trip through PEP 440 syntax.
        let requested = context
            .requests
            .get(&(parent.clone(), package.clone()))?
            .as_ref()?;
        if !requested.contains(version)
            || reduced.iter().exactly_one().is_err()
            || (*requested != Range::full()
                && Range::from(requested.to_string().parse::<VersionSpecifiers>().ok()?)
                    != *requested)
        {
            return None;
        }

        let (source, neighbors) = self.availability(context, name, version, requested, reduced)?;
        let request = self.dependency_range(package, requested);
        let reason = self.format_version_reason(reason, false);
        let concludes_root_request = matches!(&**parent, PubGrubPackageInner::Root(None))
            && self.workspace_members.is_empty()
            && last_step.is_some_and(|step| {
                step.shared_id.is_none()
                    && step.terms.len() == 1
                    && matches!(step.terms.get(parent), Some(Term::Positive(_)))
            });
        if concludes_root_request {
            let subject = if context.build_isolation {
                "The build requires"
            } else {
                "You require"
            };
            let message = if *requested == Range::full() {
                format!(
                    "{subject} {request}, but only {package}=={version} is available{source}, and it {reason}.{neighbors}"
                )
            } else {
                format!(
                    "{subject} {request}, but the only available match{source}, {package}=={version}, {reason}.{neighbors}"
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
        let next_step = External::FromDependencyOf(
            parent.clone(),
            parent_versions.clone(),
            package.clone(),
            requested.clone(),
        );
        Some(CandidateExplanation {
            message,
            next_step: Some(next_step),
        })
    }

    /// Verify uniqueness at the selected source. If there are other releases, report
    /// the nearest one on each side of the requested range.
    fn availability(
        &self,
        context: &SoleCandidateContext<'_>,
        name: &PackageName,
        version: &Version,
        requested: &Range<Version>,
        reduced: &Range<Version>,
    ) -> Option<(&'static str, String)> {
        if let Some(url) = context.fork_urls.get(name) {
            let source = match &url.parsed_url {
                ParsedUrl::Path(_) | ParsedUrl::Directory(_) => " at the specified path",
                ParsedUrl::GitPath(_) | ParsedUrl::GitDirectory(_) => {
                    " from the specified Git source"
                }
                ParsedUrl::Archive(_) => " at the specified URL",
            };
            return Some((source, String::new()));
        }

        // An interval has one match if neither neighbor matches. The solver knows
        // about installed versions even if they're absent from the index.
        let known = context.known_versions.get(name)?;
        let position = known.binary_search(version).ok()?;
        let lower = known[..position].last();
        let upper = known.get(position + 1);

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
        let source = if context.fork_indexes.get(name).is_some() {
            " on the specified index"
        } else if context.first_of_multiple_indexes {
            " under the current index policy"
        } else {
            ""
        };
        let neighbors = match (lower, upper) {
            (None, None) => String::new(),
            (Some(lower), Some(upper)) => format!(
                "\nThe nearest versions uv found below and above that range are {lower} and {upper}."
            ),
            (Some(other), None) | (None, Some(other))
                if known.len() == 2 && available.iter().eq(known.iter()) =>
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

/// Find the only version left by an availability premise and the reason for its rejection.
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
    // The availability and rejection must together rule out the whole request, even if
    // the consumer asks for a broader range than the intermediate proof step.
    if dependency != package || other != package || reduced.difference(missing) != *rejected {
        return None;
    }

    Some((version, reason))
}
