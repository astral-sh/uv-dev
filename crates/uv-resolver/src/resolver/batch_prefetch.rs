use std::cmp::min;
use std::iter::{from_fn, once, once_with};
use std::sync::Arc;

use itertools::Itertools;
use pubgrub::Term;
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::{debug, trace};
use uv_resolver_types::PackageNodeKind;

use crate::candidate_selector::CandidateSelector;
use crate::prioritized_distribution::CompatibleDist;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::lookahead::Trigger;
use crate::resolver::requests::{MetadataRequest, MetadataRequests};
use crate::version_map::{VersionMap, VersionMapDistHandle};
use crate::{PythonRequirement, ResolveError, ResolverEnvironment, VersionsResponse};
use uv_client::SidecarObserver;
use uv_distribution_types::{BuiltDist, Dist, IndexCapabilities, IndexMetadata, Name};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::MarkerTree;

enum BatchPrefetchStrategy {
    /// Go through the next versions assuming the existing selection and its constraints
    /// remain.
    Compatible {
        compatible: Range<Version>,
        previous: Version,
    },
    /// We encounter cases (botocore) where the above doesn't work: Say we previously selected
    /// a==x.y.z, which depends on b==x.y.z. a==x.y.z is incompatible, but we don't know that
    /// yet. We just selected b==x.y.z and want to prefetch, since for all versions of a we try,
    /// we have to wait for the matching version of b. The exiting range gives us only one version
    /// of b, so the compatible strategy doesn't prefetch any version. Instead, we try the next
    /// heuristic where the next version of b will be x.y.(z-1) and so forth.
    InOrder { previous: Version },
}

/// Prefetch a large number of versions if we already unsuccessfully tried many versions.
///
/// This is an optimization specifically targeted at cold cache urllib3/boto3/botocore, where we
/// have to fetch the metadata for a lot of versions.
///
/// Note that these all heuristics that could totally prefetch lots of irrelevant versions.
#[derive(Clone)]
pub(crate) struct BatchPrefetcher {
    // Types to determine whether we need to prefetch.
    tried_versions: FxHashMap<PackageName, FxHashSet<Version>>,
    last_prefetch: FxHashMap<PackageName, usize>,
    refill_on: FxHashMap<PackageName, Version>,
    // Types to execute the prefetch.
    prefetch_runner: BatchPrefetcherRunner,
}

/// The types that are needed for running the batch prefetching after we determined that we need to
/// prefetch.
///
/// These types are shared (e.g., `Arc`) so they can be cheaply cloned and moved between threads.
#[derive(Clone)]
pub(crate) struct BatchPrefetcherRunner {
    capabilities: IndexCapabilities,
    requests: MetadataRequests,
}

impl BatchPrefetcher {
    pub(crate) fn new(capabilities: IndexCapabilities, requests: MetadataRequests) -> Self {
        Self {
            tried_versions: FxHashMap::default(),
            last_prefetch: FxHashMap::default(),
            refill_on: FxHashMap::default(),
            prefetch_runner: BatchPrefetcherRunner {
                capabilities,
                requests,
            },
        }
    }

    /// Prefetch a large number of versions if we already unsuccessfully tried many versions.
    pub(crate) fn prefetch_batches(
        &mut self,
        downloads: Option<SidecarObserver<'_>>,
        next: &PubGrubPackage,
        index: Option<&IndexMetadata>,
        version: &Version,
        current_range: &Range<Version>,
        unchangeable_constraints: Option<&Term<Range<Version>>>,
        python_requirement: &PythonRequirement,
        selector: &CandidateSelector,
        env: &ResolverEnvironment,
    ) -> Result<(), ResolveError> {
        let PubGrubPackageInner::Package {
            name,
            kind: PackageNodeKind::Base,
            marker: MarkerTree::TRUE,
        } = &**next
        else {
            return Ok(());
        };

        let (num_tried, do_prefetch) = self.should_prefetch(next);
        let trigger = if do_prefetch {
            // This is immediate, we already fetched the version map.
            let versions_response = self
                .prefetch_runner
                .requests
                .request_package(name, index)?
                .wait();
            let phase = BatchPrefetchStrategy::Compatible {
                compatible: current_range.clone(),
                previous: version.clone(),
            };
            self.last_prefetch.insert(name.clone(), num_tried);
            self.prefetch_runner.send_prefetch(
                name,
                unchangeable_constraints,
                min(num_tried, 50),
                &versions_response,
                phase,
                python_requirement,
                selector,
                env,
            )?
        } else {
            // Larger batches already overlap. On the first choice there
            // is no evidence of a backtracking walk.
            if !(1..40).contains(&num_tried) {
                return Ok(());
            }
            let Some(downloads) = downloads.filter(|d| d.observed_any()) else {
                return Ok(());
            };
            let highest = selector.use_highest_version(name, env);
            let Some(trigger) = self.prediction_trigger(name, version, num_tried, highest) else {
                return Ok(());
            };
            let requests = &self.prefetch_runner.requests;
            requests.cached_package(name, index).and_then(|response| {
                let VersionsResponse::Found(maps) = &*response else {
                    return None;
                };
                let [map] = maps.as_slice() else {
                    return None;
                };
                if !downloads.contains(name, map.index()?) {
                    return None;
                }
                self.prefetch_runner.predict_window(
                    map,
                    version,
                    current_range,
                    unchangeable_constraints,
                    python_requirement,
                    highest,
                    trigger,
                )
            })
        };
        if let Some(trigger) = trigger {
            self.refill_on.insert(name.clone(), trigger);
        } else {
            self.refill_on.remove(name);
        }

        Ok(())
    }

    /// Each time we tried a version for a package, we register that here.
    pub(crate) fn version_tried(&mut self, package: &PubGrubPackage, version: &Version) {
        // Only track base packages, no virtual packages from extras.
        let PubGrubPackageInner::Package {
            name,
            kind: PackageNodeKind::Base,
            marker: MarkerTree::TRUE,
        } = &**package
        else {
            return;
        };
        self.tried_versions
            .entry(name.clone())
            .or_default()
            .insert(version.clone());
    }

    /// After 5, 10, 20, 40 tried versions, prefetch that many versions to start early but not
    /// too aggressive. Later we schedule the prefetch of 50 versions every 20 versions, this gives
    /// us a good buffer until we see prefetch again and is high enough to saturate the task pool.
    fn should_prefetch(&self, next: &PubGrubPackage) -> (usize, bool) {
        let PubGrubPackageInner::Package {
            name,
            kind: PackageNodeKind::Base,
            marker: MarkerTree::TRUE,
        } = &**next
        else {
            return (0, false);
        };

        let num_tried = self.tried_versions.get(name).map_or(0, FxHashSet::len);
        let previous_prefetch = self.last_prefetch.get(name).copied().unwrap_or_default();
        let do_prefetch = (num_tried >= 5 && previous_prefetch < 5)
            || (num_tried >= 10 && previous_prefetch < 10)
            || (num_tried >= 20 && previous_prefetch < 20)
            || (num_tried >= 20 && num_tried - previous_prefetch >= 20);
        (num_tried, do_prefetch)
    }

    /// Log stats about how many versions we tried.
    pub(crate) fn log_tried_versions(&self) {
        let total_versions: usize = self.tried_versions.values().map(FxHashSet::len).sum();
        let mut tried_versions: Vec<_> = self
            .tried_versions
            .iter()
            .map(|(name, versions)| (name, versions.len()))
            .collect();
        tried_versions.sort_by(|(p1, c1), (p2, c2)| {
            c1.cmp(c2)
                .reverse()
                .then(p1.to_string().cmp(&p2.to_string()))
        });
        let counts = tried_versions
            .iter()
            .map(|(package, count)| format!("{package} {count}"))
            .join(", ");
        debug!("Tried {total_versions} versions: {counts}");
    }

    /// Start on a monotone walk or refill after consuming the last prediction.
    fn prediction_trigger(
        &self,
        name: &PackageName,
        version: &Version,
        num_tried: usize,
        highest: bool,
    ) -> Option<Trigger> {
        if let Some(target) = self.refill_on.get(name) {
            return (target == version).then_some(Trigger::Refill);
        }
        // A walk can cross from cached to uncached releases before the
        // first ordinary batch starts. Check at most four earlier choices.
        if num_tried >= 5 {
            return None;
        }
        let advancing = self.tried_versions.get(name)?.iter().all(|previous| {
            if highest {
                version < previous
            } else {
                version > previous
            }
        });
        advancing.then_some(Trigger::Startup)
    }
}

impl BatchPrefetcherRunner {
    /// Fill a short window in the first range that yields a sidecar. Refill
    /// on demand for the nearest prediction, even if further reads were denied.
    fn predict_window(
        &self,
        map: &VersionMap,
        version: &Version,
        current_range: &Range<Version>,
        unchanging: Option<&Term<Range<Version>>>,
        python_requirement: &PythonRequirement,
        highest: bool,
        trigger: Trigger,
    ) -> Option<Version> {
        let after = if highest {
            Range::strictly_lower_than(version.clone())
        } else {
            Range::strictly_higher_than(version.clone())
        };
        // An exact pin can move with each release of its parent.
        let compatible = once(after.intersection(current_range));
        let fallback = once_with(move || match unchanging {
            Some(Term::Positive(root)) => after.intersection(root),
            Some(Term::Negative(root)) => after.difference(root),
            None => after,
        });
        // Limit overfetch on the first retry. A refill may look one release further.
        let width = if matches!(trigger, Trigger::Startup) {
            3
        } else {
            4
        };
        let mut first = None;
        for range in compatible.chain(fallback) {
            if range.bounding_range().is_none() {
                continue;
            }
            let mut candidates = prediction_candidates(map, &range, highest);
            for slot in 0..width {
                match next_sidecar(&mut candidates, python_requirement) {
                    Ok(Some((version, dist))) => {
                        let trigger = if slot == 0 {
                            trigger
                        } else {
                            Trigger::Further
                        };
                        let name = dist.name();
                        trace!("Offering sidecar prediction for: {name}=={version}");
                        if !self.requests.predict(dist, trigger) {
                            return first;
                        }
                        first.get_or_insert_with(|| version.clone());
                    }
                    Ok(None) => break,
                    Err(NeedsDemand) => return first,
                }
            }
            if first.is_some() {
                break;
            }
        }
        first
    }

    /// Given that the conditions for prefetching are met, find the versions to prefetch and
    /// send the prefetch requests.
    fn send_prefetch(
        &self,
        name: &PackageName,
        unchangeable_constraints: Option<&Term<Range<Version>>>,
        total_prefetch: usize,
        versions_response: &Arc<VersionsResponse>,
        mut phase: BatchPrefetchStrategy,
        python_requirement: &PythonRequirement,
        selector: &CandidateSelector,
        env: &ResolverEnvironment,
    ) -> Result<Option<Version>, ResolveError> {
        let VersionsResponse::Found(version_map) = &**versions_response else {
            return Ok(None);
        };

        let mut prefetch_count = 0;
        let mut trigger = None;
        for slot in 0..total_prefetch {
            let candidate = match phase {
                BatchPrefetchStrategy::Compatible {
                    compatible,
                    previous,
                } => {
                    let candidate =
                        selector.select_no_preference(name, &compatible, version_map, env);
                    VersionMap::check_proxy_mapping_errors(version_map)?;

                    if let Some(candidate) = candidate {
                        let compatible =
                            compatible.difference(&Range::singleton(candidate.version().clone()));
                        phase = BatchPrefetchStrategy::Compatible {
                            compatible,
                            previous: candidate.version().clone(),
                        };
                        candidate
                    } else {
                        // We exhausted the compatible version, switch to ignoring the existing
                        // constraints on the package and instead going through versions in order.
                        phase = BatchPrefetchStrategy::InOrder { previous };
                        continue;
                    }
                }
                BatchPrefetchStrategy::InOrder { previous } => {
                    let mut range = if selector.use_highest_version(name, env) {
                        Range::strictly_lower_than(previous)
                    } else {
                        Range::strictly_higher_than(previous)
                    };
                    // If we have constraints from root, don't go beyond those. Example: We are
                    // prefetching for foo 1.60 and have a dependency for `foo>=1.50`, so we should
                    // only prefetch 1.60 to 1.50, knowing 1.49 will always be rejected.
                    if let Some(unchangeable_constraints) = &unchangeable_constraints {
                        range = match unchangeable_constraints {
                            Term::Positive(constraints) => range.intersection(constraints),
                            Term::Negative(negative_constraints) => {
                                range.difference(negative_constraints)
                            }
                        };
                    }
                    let candidate = selector.select_no_preference(name, &range, version_map, env);
                    VersionMap::check_proxy_mapping_errors(version_map)?;

                    if let Some(candidate) = candidate {
                        phase = BatchPrefetchStrategy::InOrder {
                            previous: candidate.version().clone(),
                        };
                        candidate
                    } else {
                        // Both strategies exhausted their candidates.
                        break;
                    }
                }
            };

            let Some(dist) = candidate.compatible() else {
                continue;
            };

            // Avoid prefetching source distributions, which could be expensive.
            let Some(wheel) = dist.wheel() else {
                continue;
            };

            // Avoid prefetching built distributions that don't support _either_ PEP 658 (`.metadata`)
            // or range requests.
            if !(wheel.file.dist_info_metadata.is_some()
                || self.capabilities.supports_range_requests(&wheel.index))
            {
                debug!("Abandoning prefetch for {wheel} due to missing registry capabilities");
                return Ok(None);
            }

            // Avoid prefetching for distributions that don't satisfy the Python requirement.
            if !satisfies_python(dist, python_requirement) {
                continue;
            }

            let dist = dist.for_resolution();

            // Emit a request to fetch the metadata for this version.
            trace!(
                "Prefetching {prefetch_count} ({}) {}",
                match phase {
                    BatchPrefetchStrategy::Compatible { .. } => "compatible",
                    BatchPrefetchStrategy::InOrder { .. } => "in order",
                },
                dist
            );
            prefetch_count += 1;
            if total_prefetch < 40 && slot + 1 == total_prefetch {
                trigger = Some(candidate.version().clone());
            }

            self.requests
                .enqueue_metadata(MetadataRequest::Resolved(dist))?;
        }

        match prefetch_count {
            0 => debug!("No `{name}` versions to prefetch"),
            1 => debug!("Prefetched 1 `{name}` version"),
            _ => debug!("Prefetched {prefetch_count} `{name}` versions"),
        }

        Ok(trigger)
    }
}

fn prediction_candidates<'a>(
    map: &'a VersionMap,
    range: &'a Range<Version>,
    highest: bool,
) -> impl Iterator<Item = (&'a Version, VersionMapDistHandle<'a>)> {
    let mut candidates = map.iter(range);
    from_fn(move || {
        if highest {
            candidates.next_back()
        } else {
            candidates.next()
        }
    })
    .take(8)
    .filter(move |&(version, _)| !version.any_prerelease() && range.contains(version))
}

/// An unusable release (e.g., all wheels yanked) can be skipped. A release
/// requiring ordinary sidecar selection ends the prediction in this direction.
struct NeedsDemand;

fn next_sidecar<'a>(
    candidates: &mut impl Iterator<Item = (&'a Version, VersionMapDistHandle<'a>)>,
    python_requirement: &PythonRequirement,
) -> Result<Option<(&'a Version, Dist)>, NeedsDemand> {
    for (version, handle) in candidates {
        let prioritized = handle.for_prediction(version).ok_or(NeedsDemand)?;
        let Some(dist) = prioritized.get() else {
            continue;
        };
        let CompatibleDist::CompatibleWheel { wheel, .. } = &dist else {
            return Err(NeedsDemand);
        };
        if wheel.filename.variant().is_some()
            || wheel
                .file
                .dist_info_metadata
                .as_ref()
                .ok_or(NeedsDemand)?
                .is_empty()
            || wheel.file.hashes.is_empty()
            || !satisfies_python(&dist, python_requirement)
            || !wheel
                .file
                .location
                .to_url()
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
        {
            return Err(NeedsDemand);
        }
        let wheel = BuiltDist::Registry(prioritized.built_dist().ok_or(NeedsDemand)?);
        return Ok(Some((version, Dist::Built(wheel))));
    }
    Ok(None)
}

fn satisfies_python(dist: &CompatibleDist, python_requirement: &PythonRequirement) -> bool {
    match dist {
        CompatibleDist::InstalledDist(_) => {}
        CompatibleDist::SourceDist { sdist, .. }
        | CompatibleDist::IncompatibleWheel { sdist, .. } => {
            // Source distributions must meet both the _target_ Python version and the
            // _installed_ Python version (to build successfully).
            if let Some(requires_python) = sdist.file.requires_python.as_ref() {
                if !python_requirement
                    .installed()
                    .is_contained_by(requires_python)
                {
                    return false;
                }
                if !python_requirement.target().is_contained_by(requires_python) {
                    return false;
                }
            }
        }
        CompatibleDist::CompatibleWheel { wheel, .. } => {
            // Wheels must meet the _target_ Python version.
            if let Some(requires_python) = wheel.file.requires_python.as_ref() {
                if !python_requirement.target().is_contained_by(requires_python) {
                    return false;
                }
            }
        }
    }

    true
}
