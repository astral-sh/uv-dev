use std::cmp::min;
use std::ops::{Bound, RangeBounds};
use std::sync::Arc;

use itertools::Itertools;
use pubgrub::{Id, State, Term};
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::{debug, trace};
use uv_resolver_types::PackageNodeKind;

use crate::candidate_selector::CandidateSelector;
use crate::dependency_provider::UvDependencyProvider;
use crate::prioritized_distribution::CompatibleDist;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::requests::{MetadataRequest, MetadataRequests};
use crate::version_map::VersionMap;
use crate::{PythonRequirement, ResolveError, ResolverEnvironment, VersionsResponse};
use uv_distribution_types::{IndexCapabilities, IndexMetadata};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::MarkerTree;

/// Frozen selector inputs for a batch. A suspended batch resumes with its original
/// environment and index response, even in a child fork.
#[derive(Clone)]
struct PrefetchBatch {
    name: PackageName,
    permanent: Option<Term<Range<Version>>>,
    versions: Arc<VersionsResponse>,
    python_requirement: PythonRequirement,
    env: ResolverEnvironment,
    highest_first: bool,
}

impl PrefetchBatch {
    fn reached(&self, demand: &Version, version: &Version) -> bool {
        if self.highest_first {
            demand <= version
        } else {
            demand >= version
        }
    }
}

/// The unsent suffix of an ordered fallback.
#[derive(Clone)]
struct SuspendedBatch {
    batch: PrefetchBatch,
    previous: Version,
    remaining: usize,
}

/// Keep one continuation per backtracking package. Entries exist only for
/// packages that triggered a batch. Forks share the saved selector inputs.
#[derive(Clone, Default)]
struct PrefetchProgress {
    tried_at_last_batch: usize,
    suspended: Option<Arc<SuspendedBatch>>,
}

impl PrefetchProgress {
    fn resume_if_needed(
        &mut self,
        version: &Version,
        runner: &BatchPrefetcherRunner,
        selector: &CandidateSelector,
    ) -> Result<(), ResolveError> {
        if let Some(suspended) = self
            .suspended
            .take_if(|tail| tail.batch.reached(version, &tail.previous))
        {
            let SuspendedBatch {
                batch,
                previous,
                remaining,
            } = Arc::unwrap_or_clone(suspended);
            trace!(
                "Resuming ordered prefetch for {} after {previous}",
                batch.name
            );
            let tail = runner.send_prefetch(
                batch,
                BatchPrefetchStrategy::InOrder { previous },
                remaining,
                None,
                selector,
            )?;
            debug_assert!(tail.is_none());
        }
        Ok(())
    }
}

struct PrefetchLimit<'a> {
    demand: &'a Version,
    bounds: (Bound<&'a Version>, Bound<&'a Version>),
}

impl<'a> PrefetchLimit<'a> {
    fn new(demand: &'a Version, term: &'a Term<Range<Version>>) -> Option<Self> {
        let Term::Positive(range) = term else {
            return None;
        };
        // A parent may pin a different release on each attempt, as in botocore.
        if range.is_singleton_constraint() {
            return None;
        }
        Some(Self {
            demand,
            bounds: range.bounding_range()?,
        })
    }
}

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
    progress: FxHashMap<PackageName, PrefetchProgress>,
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
            progress: FxHashMap::default(),
            prefetch_runner: BatchPrefetcherRunner {
                capabilities,
                requests,
            },
        }
    }

    /// Prefetch a large number of versions if we already unsuccessfully tried many versions.
    pub(crate) fn prefetch_batches(
        &mut self,
        state: &State<UvDependencyProvider>,
        package: Id<PubGrubPackage>,
        index: Option<&IndexMetadata>,
        version: &Version,
        current_range: &Range<Version>,
        python_requirement: &PythonRequirement,
        selector: &CandidateSelector,
        env: &ResolverEnvironment,
    ) -> Result<(), ResolveError> {
        let next = &state.package_store[package];
        let PubGrubPackageInner::Package {
            name,
            kind: PackageNodeKind::Base,
            marker: MarkerTree::TRUE,
        } = &**next
        else {
            return Ok(());
        };

        // The current demand is already queued. Start the deferred work before waiting
        // for its metadata so requests can overlap if the parent requirement changes.
        let previous_prefetch = if let Some(progress) = self.progress.get_mut(name) {
            progress.resume_if_needed(version, &self.prefetch_runner, selector)?;
            progress.tried_at_last_batch
        } else {
            0
        };

        let num_tried = self.tried_versions.get(name).map_or(0, FxHashSet::len);
        if !Self::should_prefetch(num_tried, previous_prefetch) {
            return Ok(());
        }
        let total_prefetch = min(num_tried, 50);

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

        let progress = self.progress.entry(name.clone()).or_default();
        progress.tried_at_last_batch = num_tried;

        let solution = &state.partial_solution;
        let batch = PrefetchBatch {
            name: name.clone(),
            permanent: solution.unchanging_term_for_package(package).cloned(),
            versions: versions_response,
            python_requirement: python_requirement.clone(),
            env: env.clone(),
            highest_first: selector.use_highest_version(name, env),
        };
        let limit = if progress.suspended.is_none() {
            solution
                .term_at_shallowest_backtrack(package)
                .and_then(|term| PrefetchLimit::new(version, term))
        } else {
            None
        };
        if let Some(suspended) =
            self.prefetch_runner
                .send_prefetch(batch, phase, total_prefetch, limit, selector)?
        {
            progress.suspended = Some(Arc::new(suspended));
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
    fn should_prefetch(num_tried: usize, previous_prefetch: usize) -> bool {
        (num_tried >= 5 && previous_prefetch < 5)
            || (num_tried >= 10 && previous_prefetch < 10)
            || (num_tried >= 20 && previous_prefetch < 20)
            || (num_tried >= 20 && num_tried - previous_prefetch >= 20)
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
}

impl BatchPrefetcherRunner {
    /// Send the batch or return its unsent suffix when ordered speculation reaches the limit.
    fn send_prefetch(
        &self,
        batch: PrefetchBatch,
        mut phase: BatchPrefetchStrategy,
        total_prefetch: usize,
        mut limit: Option<PrefetchLimit<'_>>,
        selector: &CandidateSelector,
    ) -> Result<Option<SuspendedBatch>, ResolveError> {
        let VersionsResponse::Found(version_map) = &*batch.versions else {
            return Ok(None);
        };
        let name = &batch.name;
        let env = &batch.env;
        let mut tail = None;
        let mut prefetch_count = 0;
        for index in 0..total_prefetch {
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
                    let mut range = if batch.highest_first {
                        Range::strictly_lower_than(previous.clone())
                    } else {
                        Range::strictly_higher_than(previous.clone())
                    };
                    // If we have constraints from root, don't go beyond those. Example: We are
                    // prefetching for foo 1.60 and have a dependency for `foo>=1.50`, so we should
                    // only prefetch 1.60 to 1.50, knowing 1.49 will always be rejected.
                    if let Some(unchangeable_constraints) = &batch.permanent {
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
                        // Check after selection so the index and prerelease policies see
                        // the same range. Suspend only if there is still lookahead before
                        // the cutoff, otherwise this demand should release the suffix too.
                        if let Some(boundary) = &limit
                            && !boundary.bounds.contains(candidate.version())
                        {
                            if !batch.reached(boundary.demand, &previous) {
                                trace!(
                                    "Suspending ordered prefetch for {name} before {}",
                                    candidate.version()
                                );
                                tail = Some((previous, total_prefetch - index));
                                break;
                            }
                            limit = None;
                        }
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
            if !satisfies_python(dist, &batch.python_requirement) {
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

            self.requests
                .enqueue_metadata(MetadataRequest::Resolved(dist))?;
        }

        match prefetch_count {
            0 => debug!("No `{name}` versions to prefetch"),
            1 => debug!("Prefetched 1 `{name}` version"),
            _ => debug!("Prefetched {prefetch_count} `{name}` versions"),
        }

        Ok(tail.map(|(previous, remaining)| SuspendedBatch {
            batch,
            previous,
            remaining,
        }))
    }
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
