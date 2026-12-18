//! Explain why none of the eligible releases can satisfy both requests.

use std::ops::Bound::{self, Unbounded};
use std::sync::Arc;

use itertools::Itertools;
use pubgrub::{DerivationTree, External, VersionSet};
use rustc_hash::FxHashMap;

use uv_configuration::IndexStrategy;
use uv_distribution_types::RequirementSource;
use uv_normalize::PackageName;
use uv_pep440::{Version, VersionSpecifier, VersionSpecifiers};
use uv_types::InstalledPackagesProvider;

use super::ResolverState;
use super::availability::{UnavailableReason, UnavailableVersion};
use crate::VersionsResponse;
use crate::error::{ConflictingBound, ErrorTree};
use crate::fork_indexes::ForkIndexes;
use crate::fork_urls::ForkUrls;
use crate::prioritized_distribution::{IncompatibleDist, IncompatibleSource, IncompatibleWheel};
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::version_map::VersionMap;

mod candidates;

type Versions<'a> = &'a Range<Version>;
type Request<'a> = (&'a PubGrubPackage, Versions<'a>);

/// A failed proof made up entirely of two direct requests and dependencies
/// of one package on the other. Parent releases may be absent or yanked.
struct History<'a> {
    parent: Request<'a>,
    child: Request<'a>,
    yanks: Vec<(Versions<'a>, &'a IncompatibleDist)>,
    edges: Vec<(Versions<'a>, Versions<'a>)>,
}

impl<'a> History<'a> {
    fn from_proof(proof: &'a ErrorTree) -> Option<Self> {
        let mut pending = vec![proof];
        let mut requests = Vec::new();
        let mut pair = None;
        let mut edges = Vec::new();
        let mut yanks = Vec::new();
        let mut unavailable = None;
        while let Some(step) = pending.pop() {
            match step {
                DerivationTree::Derived(step) => {
                    if step.shared_id.is_some() {
                        return None;
                    }
                    pending.extend([step.cause2.as_ref(), step.cause1.as_ref()]);
                }
                DerivationTree::External(External::FromDependencyOf(
                    parent,
                    releases,
                    child,
                    required,
                )) => {
                    if matches!(&**parent, PubGrubPackageInner::Root(None)) {
                        if requests.len() == 2 {
                            return None;
                        }
                        requests.push((child, required));
                    } else {
                        if *pair.get_or_insert((parent, child)) != (parent, child) {
                            return None;
                        }
                        edges.push((releases, required));
                    }
                }
                DerivationTree::External(External::NoVersions(package, _)) => {
                    if *unavailable.get_or_insert(package) != package {
                        return None;
                    }
                }
                DerivationTree::External(External::Custom(
                    package,
                    versions,
                    UnavailableReason::Version(UnavailableVersion::IncompatibleDist(
                        reason @ (IncompatibleDist::Source(IncompatibleSource::Yanked(_))
                        | IncompatibleDist::Wheel(IncompatibleWheel::Yanked(_))),
                    )),
                )) => {
                    if *unavailable.get_or_insert(package) != package {
                        return None;
                    }
                    yanks.push((versions, reason));
                }
                DerivationTree::External(External::NotRoot(..) | External::Custom(..)) => {
                    return None;
                }
            }
        }
        let (parent, child) = pair?;
        if parent == child || unavailable.is_some_and(|package| package != parent) {
            return None;
        }
        Some(Self {
            parent: *requests.iter().find(|(package, _)| *package == parent)?,
            child: *requests.iter().find(|(package, _)| *package == child)?,
            yanks,
            edges,
        })
    }

    fn ranges(&self) -> Option<Range<Version>> {
        let (_, requested) = self.parent;
        let dependencies = self
            .edges
            .iter()
            .filter(|(releases, _)| !requested.is_disjoint(releases))
            .map(|(_, required)| *required);
        // A lone dependency range is already easy to read in the full report.
        // When yanks are present, a derived term can include yanked releases
        // that never declared the dependency.
        if self.yanks.is_empty() && dependencies.clone().all_equal() {
            return None;
        }
        Some(
            dependencies
                .flat_map(|required| required.encoded_versions().iter())
                .map(|(start, end)| (start.cloned(), end.cloned()))
                .collect(),
        )
    }

    fn explain(&self, parent_request: &str, child_request: &str) -> Option<String> {
        let ranges = self.ranges()?;
        let (child, requested) = self.child;
        let (start, end) = requested.encoded_versions().bounding_range()?;
        if !ranges.is_disjoint(&Range::from_range_bounds((start, end))) {
            return None;
        }

        if let Ok(interval) = ranges.encoded_versions().iter().exactly_one() {
            let bound = quote(interval)?;
            return Some(format!(
                "The eligible releases matching {parent_request} require {child}{bound}, which rules out the requested {child_request}."
            ));
        }

        // Show the nearest intervals with both endpoints. Reporting only the
        // lowest bound could suggest a version that none of these ranges admit.
        let below = ranges.intersection(&Range::from_range_bounds((Unbounded, end)));
        let above = ranges.intersection(&Range::from_range_bounds((start, Unbounded)));
        let explanation = match (
            below.encoded_versions().iter().next_back(),
            above.encoded_versions().iter().next(),
        ) {
            (Some(lower), Some(upper)) => format!(
                "That requirement falls between {child}{} and {child}{}.",
                quote(lower)?,
                quote(upper)?
            ),
            (None, Some(lowest)) => format!(
                "It's below even the lowest dependency range, {child}{}.",
                quote(lowest)?
            ),
            (Some(highest), None) => format!(
                "It's above even the highest dependency range, {child}{}.",
                quote(highest)?
            ),
            (None, None) => return None,
        };
        Some(format!(
            "No eligible release matching {parent_request} can use the requested {child_request}. {explanation}"
        ))
    }
}

impl<InstalledPackages: InstalledPackagesProvider> ResolverState<InstalledPackages> {
    /// Read the proof before projecting ranges onto the published versions.
    /// Disjoint lists of releases need not mean the requirements themselves conflict.
    pub(super) fn conflicting_bound(
        &self,
        proof: &ErrorTree,
        known_versions: &FxHashMap<PackageName, Arc<[Version]>>,
        urls: &ForkUrls,
        indexes: &ForkIndexes,
    ) -> Option<ConflictingBound> {
        let history = History::from_proof(proof)?;
        let parent_request = self.direct_request(history.parent, urls, indexes)?;
        let child_request = self.direct_request(history.child, urls, indexes)?;

        let mut summary = history.explain(&parent_request, &child_request)?;
        let candidates = if history.yanks.is_empty() {
            None
        } else {
            let known = known_versions.get(history.parent.0.name_no_root()?)?;
            let (yanks, candidates) = history.release_details(known)?;
            summary.push('\n');
            summary.push_str(&yanks);
            Some(candidates)
        };
        if let Some(note) = self.first_index_note(history.parent.0) {
            summary.push('\n');
            summary.push_str(&note);
        }
        Some(ConflictingBound {
            summary,
            candidates,
        })
    }

    /// A compatible release may exist on an index that the search policy skipped.
    fn first_index_note(&self, package: &PubGrubPackage) -> Option<String> {
        if *self.selector.index_strategy() != IndexStrategy::FirstIndex {
            return None;
        }
        let name = package.name_no_root()?;
        // A Torch backend can set its own index strategy and search order.
        if self
            .options
            .torch_backend
            .as_ref()
            .is_some_and(|backend| backend.applies_to(name))
        {
            return None;
        }
        let response = self.index.implicit().get(name)?;
        let VersionsResponse::Found(maps) = response.as_ref() else {
            return None;
        };
        let found = maps
            .iter()
            .filter_map(VersionMap::index)
            .exactly_one()
            .ok()?;
        let mut search = self.locations.fetch_indexes().enumerate();
        let (position, index) = search.find(|(_, index)| index.url() == found)?;
        search.next()?;

        let label = index.name.as_ref().map_or_else(
            || format!("index {} in the search order", position + 1),
            |name| format!("the `{name}` index"),
        );
        Some(format!(
            "The `first-index` strategy skipped later indexes for {package} after finding it on {label}."
        ))
    }

    /// Quote the specifiers from the input. Converting an inclusive lower and
    /// upper bound to a pin, for example, could opt into a yanked release.
    fn direct_request(
        &self,
        (package, required): Request<'_>,
        urls: &ForkUrls,
        indexes: &ForkIndexes,
    ) -> Option<String> {
        let name = package.name_no_root()?;
        if *package != PubGrubPackage::base(name.clone())
            || self.constraints.get(name).is_some()
            || self.modifiers.has_scoped_package(name)
            || self
                .modifiers
                .global_overrides()
                .any(|entry| entry.name == *name)
            || urls.contains_key(name)
            || indexes.get(name).is_some()
        {
            return None;
        }
        let request = self
            .requirements
            .iter()
            .filter(|entry| entry.name == *name)
            .exactly_one()
            .ok()?;
        if !request.marker.is_true() || !request.extras.is_empty() || !request.groups.is_empty() {
            return None;
        }
        let RequirementSource::Registry { specifier, .. } = &request.source else {
            return None;
        };
        (*required == Range::from(specifier.clone()))
            .then(|| format!("{name}{}", specifier.iter().format(",")))
    }
}

fn quote(interval: (Bound<&Version>, Bound<&Version>)) -> Option<String> {
    quote_requirement(&Range::from_range_bounds(interval))
}

/// Only show a range if its spelling is faithful, including for local builds.
/// Don't introduce a pin or an explicit pre-release that could change eligibility.
fn quote_requirement(range: Versions<'_>) -> Option<String> {
    let display = range.without_local_version_sentinels();
    let outer = Range::from_range_bounds(display.bounding_range()?);
    let mut specs = if outer == Range::full() {
        vec![]
    } else {
        outer
            .to_string()
            .parse::<VersionSpecifiers>()
            .ok()?
            .to_vec()
    };
    // Some releases exclude specific dependency versions. For example, Requests
    // 2.22 through 2.24 require urllib3 in a range with two such exclusions.
    for bounds in outer.difference(&display).iter() {
        let gap = Range::from_range_bounds(bounds);
        specs.push(VersionSpecifier::not_equals_version(
            gap.as_singleton()?.clone(),
        ));
    }
    let specs = VersionSpecifiers::from_iter(specs);
    if display.is_singleton_constraint()
        || specs.iter().any(VersionSpecifier::any_prerelease)
        || Range::from(specs.clone()) != *range
    {
        return None;
    }
    Some(specs.iter().format(",").to_string())
}
