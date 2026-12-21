//! Reuse successful expansions of the same distribution metadata across universal forks.
//!
//! The cache belongs to one solve, so the overrides, conflicts and constraints stay fixed.
//! Distribution and policy checks still run for each candidate. For an eligible expansion,
//! we retain the conditions that determined which requirements were included.
//! A new fork can use the edges if those conditions hold for its Python, marker and group sets.

use std::cell::RefCell;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use uv_distribution_types::Requirement;
use uv_pep440::Version;
use uv_pep508::{MarkerEnvironment, MarkerTree};
use uv_pypi_types::{ConflictItem, ConflictItemRef};

use super::{
    Dependencies, MetadataResponse, PubGrubDependency, PubGrubPackage, PythonRequirement,
    ResolverEnvironment,
};

/// Keep overlap tests independent. Positive tests can have different witnesses.
/// Taking the union of excluded markers can create an exponentially larger decision diagram.
#[derive(Default)]
struct Overlap(Vec<(MarkerTree, bool)>);

impl Overlap {
    fn record(&mut self, marker: MarkerTree, expected: bool) {
        let test = (marker, expected);
        if self.0.last() != Some(&test) {
            self.0.push(test);
        }
    }

    fn accepts(&self, domain: MarkerTree) -> bool {
        self.0
            .iter()
            .all(|(marker, expected)| domain.is_disjoint(*marker) != *expected)
    }
}

#[derive(Default)]
struct Guard {
    python: Overlap,
    markers: Overlap,
    groups: Vec<(ConflictItem, bool)>,
}

enum Excluded {
    Group,
    Python,
    Environment,
}

/// Evaluates the same sequence of tests whether recording or running directly.
#[derive(Clone, Copy)]
pub(super) struct Applicability<'a> {
    env: &'a ResolverEnvironment,
    python: &'a PythonRequirement,
    python_marker: MarkerTree,
    record: Option<&'a RefCell<Guard>>,
}

impl<'a> Applicability<'a> {
    pub(super) fn new(env: &'a ResolverEnvironment, python: &'a PythonRequirement) -> Self {
        Self {
            env,
            python,
            python_marker: python.to_marker_tree(),
            record: None,
        }
    }

    pub(super) fn marker_environment(&self) -> Option<&MarkerEnvironment> {
        self.env.marker_environment()
    }

    fn check(
        &self,
        marker: MarkerTree,
        group: Option<ConflictItemRef<'_>>,
    ) -> Result<(), Excluded> {
        if group.is_some_and(|g| !self.env.included_by_group(g)) {
            Err(Excluded::Group)
        } else if self.python_marker.is_disjoint(marker) {
            Err(Excluded::Python)
        } else if !self.env.included_by_marker(marker) {
            Err(Excluded::Environment)
        } else {
            Ok(())
        }
    }

    pub(super) fn includes(
        &self,
        marker: MarkerTree,
        group: Option<ConflictItemRef<'_>>,
        requirement: Option<&Requirement>,
    ) -> bool {
        let result = self.check(marker, group);
        if let Some(req) = requirement {
            match result {
                Err(Excluded::Python) => tracing::trace!(
                    "Skipping {req} because of Requires-Python: {}",
                    self.python.target()
                ),
                Err(Excluded::Environment) => {
                    tracing::trace!("Skipping {req} because of {}", self.env);
                }
                _ => {}
            }
        }

        if let Some(record) = self.record {
            let mut g = record.borrow_mut();
            // When skipping an edge, any one failed test is enough to exclude it.
            match result {
                Err(Excluded::Python) => g.python.record(marker, false),
                Err(Excluded::Environment) => g.markers.record(marker, false),
                Ok(()) | Err(Excluded::Group) => {
                    if result.is_ok() {
                        g.python.record(marker, true);
                        g.markers.record(marker, true);
                    }
                    if let Some(group) = group
                        && g.groups
                            .last()
                            .is_none_or(|(item, _)| item.as_ref() != group)
                    {
                        g.groups.push((group.to_owned(), result.is_ok()));
                    }
                }
            }
        }

        result.is_ok()
    }
}

impl Guard {
    fn accepts(&self, fork: MarkerTree, scope: Applicability<'_>) -> bool {
        self.python.accepts(scope.python_marker)
            && self.markers.accepts(fork)
            && self
                .groups
                .iter()
                .all(|(item, expected)| scope.env.included_by_group(item.as_ref()) == *expected)
    }
}

struct Plan {
    version: Version,
    guard: Guard,
    dependencies: Vec<PubGrubDependency>,
}

struct Bucket {
    /// Keep the metadata alive for as long as we use its address as a key.
    _response: Arc<MetadataResponse>,
    plans: FxHashMap<PubGrubPackage, Plan>,
}

#[derive(Default)]
pub(super) struct Plans {
    active: bool,
    metadata: FxHashMap<usize, Bucket>,
}

impl Plans {
    pub(super) fn enable(&mut self) {
        self.active = true;
    }

    /// Look up or record a plan for this immutable metadata, package and version.
    /// The caller has checked Requires-Python and ruled out a system dependency
    /// that depends on which index supplied the release.
    pub(super) fn expand(
        &mut self,
        scope: Applicability<'_>,
        response: &Arc<MetadataResponse>,
        package: &PubGrubPackage,
        version: &Version,
        build: impl FnOnce(Applicability<'_>) -> Dependencies,
    ) -> Dependencies {
        let Some(fork) = scope.env.fork_markers().filter(|_| self.active) else {
            return build(scope);
        };
        let bucket = self
            .metadata
            .entry(Arc::as_ptr(response) as usize)
            .or_insert_with(|| Bucket {
                _response: Arc::clone(response),
                plans: FxHashMap::default(),
            });
        if let Some(plan) = bucket.plans.get(package) {
            if plan.version == *version
                && plan.version.release().len() == version.release().len()
                && plan.guard.accepts(fork, scope)
            {
                return Dependencies::Available(plan.dependencies.clone());
            }
        }
        let read = RefCell::default();
        let result = build(Applicability {
            record: Some(&read),
            ..scope
        });
        let Dependencies::Available(deps) = &result else {
            return result;
        };

        let plan = Plan {
            version: version.clone(),
            guard: read.into_inner(),
            dependencies: deps.clone(),
        };
        bucket.plans.insert(package.clone(), plan);
        result
    }
}
