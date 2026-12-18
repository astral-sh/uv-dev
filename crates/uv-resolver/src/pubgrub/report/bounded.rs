use pubgrub::{External, Term, VersionSet};
use rustc_hash::FxHashMap;

use uv_configuration::PrereleaseMode;
use uv_distribution_types::IndexMetadata;
use uv_pep440::{Version, VersionSpecifiers};

use super::sole_candidate::CandidateExplanation;
use super::{PubGrubReportFormatter, ReportDerived};
use crate::VersionsResponse;
use crate::error::ErrorExternal;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::UnavailableVersion;

/// A parent and child can appear with several different requirements in one proof.
/// Only quote a range if their identities unambiguously identify that requirement.
#[derive(Debug, Default)]
pub(crate) struct BoundedRequests(
    FxHashMap<(PubGrubPackage, PubGrubPackage), Option<Range<Version>>>,
);

impl BoundedRequests {
    pub(crate) fn record(
        &mut self,
        parent: &PubGrubPackage,
        package: &PubGrubPackage,
        required: &Range<Version>,
    ) {
        self.0
            .entry((parent.clone(), package.clone()))
            .and_modify(|saved| {
                if saved.as_ref() != Some(required) {
                    *saved = None;
                }
            })
            .or_insert_with(|| {
                (*required != Range::full()
                    && !required.is_singleton_constraint()
                    && required.iter().count() == 1)
                    .then(|| required.clone())
            });
    }
    /// Return both the original solver interval and its displayable form.
    fn get(
        &self,
        parent: &PubGrubPackage,
        package: &PubGrubPackage,
    ) -> Option<(&Range<Version>, Range<Version>)> {
        let raw = self.0.get(&(parent.clone(), package.clone()))?.as_ref()?;
        let display = raw.without_local_version_sentinels();
        // An exact pin would opt into yanked releases, even when equal bounds do not.
        if display.is_singleton_constraint() {
            return None;
        }
        let parsed = display.to_string().parse::<VersionSpecifiers>().ok()?;
        (Range::from(parsed) == *raw).then_some((raw, display))
    }
}

impl PubGrubReportFormatter<'_> {
    /// Explain who set the bound, why the only match failed, and where the range
    /// would need to change to admit a different release.
    pub(super) fn explain_bounded_match(
        &self,
        step: &ReportDerived,
        is_root: bool,
        edge: &ErrorExternal,
        version: &Version,
        reason: &UnavailableVersion,
        index: Option<&IndexMetadata>,
    ) -> Option<CandidateExplanation> {
        let External::FromDependencyOf(parent, parent_versions, package, reduced) = edge else {
            return None;
        };
        // These premises rule out every affected version of the parent.
        // Keep the full proof when its conclusion involves other packages.
        let Term::Positive(affected) = step.terms.get(parent)? else {
            return None;
        };
        if step.terms.len() != 1 || !affected.subset_of(parent_versions) {
            return None;
        }

        let name = package.name_no_root()?;
        // Two equal ranges (e.g., ==1.* and >=1.dev0,<2.dev0) can opt in
        // to different pre-releases when the spelling matters.
        if self.options.prerelease.mode(name) == PrereleaseMode::Explicit {
            return None;
        }
        let (required, projected) = self.bounded_requests.get(parent, package)?;
        if !required.contains(version)
            || reduced.iter().count() != 1
            || required.is_disjoint(reduced)
        {
            return None;
        }

        let response = self.index.versions(name, index)?;
        let VersionsResponse::Found(maps) = response.as_ref() else {
            return None;
        };
        let [listing] = maps.as_slice() else {
            return None;
        };
        let (below, above) = listing.neighbors(version);

        // Both intervals overlap. If neither neighbor matches, no other listed
        // release can match. A cutoff may make a neighbor unavailable to this solve.
        let included = self.included_versions.get(name)?;
        if below.into_iter().chain(above).any(|other| {
            required.contains(other) || reduced.contains(other) || !included.contains(other)
        }) {
            return None;
        }

        let request = self.dependency_range(package, &projected);
        let premise = if parent.is_root() {
            if !is_root
                || !matches!(&**parent, PubGrubPackageInner::Root(None))
                || self.is_workspace()
            {
                return None;
            }
            self.required_by_root(request)
        } else {
            // This range can also come from a constraint or override in this solve.
            let subject = if *parent_versions == Range::full()
                && self.format_workspace_member(parent).is_none()
            {
                format!("any version of {parent}")
            } else {
                self.compatible_range(parent, parent_versions).to_string()
            };
            format!("Resolving {subject} requires {request}")
        };

        let scope = self.registry_scope(index);
        let reason = self.format_version_reason(reason, false);
        let message = if let Some(alternatives) = outside_range(below, above, listing.len()) {
            format!(
                "{premise}. The only match{scope}, {name}=={version}, {reason}.\n{alternatives}"
            )
        } else {
            format!("{premise}. The only available release{scope}, {name}=={version}, {reason}.")
        };
        Some(CandidateExplanation {
            message,
            includes_dependency: true,
        })
    }
}

/// Identify the closest releases without claiming that they are installable.
fn outside_range(
    below: Option<&Version>,
    above: Option<&Version>,
    releases: usize,
) -> Option<String> {
    Some(match (below, above) {
        (None, None) => return None,
        (Some(lower), Some(upper)) => {
            format!("The nearest releases below and above that range are {lower} and {upper}.")
        }
        (Some(lower), None) if releases == 2 => {
            format!("The lower bound excludes the only other release, {lower}.")
        }
        (None, Some(upper)) if releases == 2 => {
            format!("The upper bound excludes the only other release, {upper}.")
        }
        (Some(lower), None) => {
            format!("All other releases are below that range. The nearest is {lower}.")
        }
        (None, Some(upper)) => {
            format!("All other releases are above that range. The nearest is {upper}.")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn can_quote(range: &Range<Version>) -> bool {
        let parent = PubGrubPackage::from(PubGrubPackageInner::Root(None));
        let child = PubGrubPackage::base("child".parse().expect("valid name"));
        let mut requests = BoundedRequests::default();
        requests.record(&parent, &child, range);
        requests.get(&parent, &child).is_some()
    }

    #[test]
    fn equal_bounds_must_not_be_quoted_as_a_pin() {
        let bounds = ">=1,<=1"
            .parse::<VersionSpecifiers>()
            .expect("valid bounds");
        assert!(!can_quote(&Range::from(bounds)));
    }

    #[test]
    fn quoted_bound_must_include_the_same_prereleases() {
        // This open interval includes 1rc1, but writing it as <1 would exclude it.
        assert!(!can_quote(&Range::strictly_lower_than(Version::new([
            1_u64
        ]))));
        let specifiers = "<1".parse::<VersionSpecifiers>().expect("valid specifier");
        assert!(can_quote(&Range::from(specifiers)));
    }
}
