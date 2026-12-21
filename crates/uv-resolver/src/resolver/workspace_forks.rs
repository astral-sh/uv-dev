//! Share the first decisions of a workspace solve across adjacent lockfile regions.
//!
//! Initial forks start from the same PubGrub state. They can differ in their
//! Python bounds, conflict groups and marker regions. While selecting local
//! directories we haven't used a registry preference yet. These versions
//! depend on the directory metadata shared by all forks.
//!
//! Record the marker tests through those decisions. A sibling with the same
//! Python bounds and conflict groups can use the checkpoint if it gives
//! the same answers. Abandon the checkpoint on a raw marker read, a new
//! split or a conflict.
//!
//! Prepare only consecutive siblings so the depth-first traversal owns
//! the incompatibility arena for their lifetime. Solve each region's
//! remaining dependencies and accumulate preferences in the original order.
use std::rc::Rc;
use std::sync::Arc;

use indexmap::IndexMap;
use pubgrub::Id;
use rustc_hash::FxBuildHasher;
use tracing::debug;
use uv_distribution_types::Dist;
use uv_normalize::PackageName;
use uv_preview::PreviewFeature;
use uv_pypi_types::ParsedUrl;
use uv_types::InstalledPackagesProvider;

use super::{
    ForkAction, ForkContinuation, ForkState, PendingFork, ResolverState, VerbatimParsedUrl,
};
use crate::pubgrub::PubGrubPackage;
use crate::{PythonRequirement, ResolveError, ResolverEnvironment};

// Preserve the order of first requests when validating directory sources.
type Directories = IndexMap<PackageName, Arc<VerbatimParsedUrl>, FxBuildHasher>;

struct Start {
    env: ResolverEnvironment,
    python: PythonRequirement,
    visited: Directories,
}

#[derive(Default)]
pub(super) struct WorkspaceForks {
    start: Option<Start>,
}

pub(super) struct AfterWorkspace {
    env: ResolverEnvironment,
    package: Id<PubGrubPackage>,
    visited: Rc<Directories>,
}

impl AfterWorkspace {
    pub(super) fn resume(self, mut state: ForkState<'_>) -> Result<ForkState<'_>, ResolveError> {
        // Preserve the error if a directory disappeared before this fork
        // was materialized.
        for (name, url) in self.visited.iter() {
            let _ = Dist::from_url(name.clone(), url.as_ref().clone())?;
        }
        state.env = self.env;
        state.continuation = ForkContinuation::SelectVersion {
            package: self.package,
        };
        Ok(state)
    }
}

impl WorkspaceForks {
    pub(super) fn new<I: InstalledPackagesProvider>(
        resolver: &ResolverState<I>,
        initial_regions: usize,
    ) -> Option<Box<Self>> {
        // Recording marker tests and preparing a checkpoint pays off on
        // upgrades that inherit many regions from an existing lockfile.
        const MIN_REGIONS: usize = 32;
        (initial_regions >= MIN_REGIONS
            && resolver.recorder.is_none()
            && !resolver.workspace_members.is_empty()
            && resolver.dependency_mode.is_transitive()
            && resolver.options.artifact_environments.is_empty()
            && !uv_preview::is_enabled(PreviewFeature::LockfileNormalization)
            && !uv_preview::is_enabled(PreviewFeature::WheelVariants))
        .then(Box::default)
    }

    pub(super) fn begin(
        &mut self,
        state: &mut ForkState<'_>,
        initial: bool,
        sibling: Option<&PendingFork<'_>>,
    ) {
        let enabled = initial
            && sibling.is_some_and(|next| {
                matches!(next.action, ForkAction::Initial)
                    && next.state.python_requirement == state.python_requirement
                    && next.state.env.same_groups(&state.env)
            });
        self.start = enabled.then(|| Start {
            env: state.env.clone(),
            python: state.python_requirement.clone(),
            visited: Directories::default(),
        });
        state.env.record_marker_tests(enabled);
    }

    pub(super) fn disable(&mut self, env: &mut ResolverEnvironment) {
        let _ = env.finish_marker_tests();
        self.start = None;
    }

    pub(super) fn picked<'a>(
        &mut self,
        state: &mut ForkState<'a>,
        next: Id<PubGrubPackage>,
        pending: &mut [PendingFork<'a>],
    ) {
        let Some(start) = &mut self.start else { return };
        let Some(name) = state.pubgrub.package_store[next].name_no_root() else {
            return;
        };
        if let Some(url) = state.fork_urls.get(name)
            && matches!(url.parsed_url, ParsedUrl::Directory(_))
        {
            if let Some(previous) = start.visited.get(name) {
                if previous != url {
                    self.disable(&mut state.env);
                }
            } else {
                start.visited.insert(name.clone(), url.clone());
            }
            return;
        }
        let Some(Start {
            env: start,
            python,
            visited,
        }) = self.start.take()
        else {
            return;
        };

        let Some(tests) = state.env.finish_marker_tests() else {
            return;
        };
        if visited.is_empty() || python != state.python_requirement || start != state.env {
            return;
        }
        let count = pending
            .iter()
            .rev()
            .take_while(|p| {
                matches!(p.action, ForkAction::Initial)
                    && start.same_groups(&p.state.env)
                    && python == p.state.python_requirement
                    && tests.matches(&p.state.env)
            })
            .count();
        if count == 0 {
            return;
        }
        debug!("Sharing workspace decisions with the next {count} forks");
        // As for other deferred fork actions, let the traversal own the arena.
        let arena = state.pubgrub.take_incompatibility_arena();
        let checkpoint = Rc::new(state.clone());
        state.pubgrub.restore_incompatibility_arena(arena);
        let visited = Rc::new(visited);
        for sibling in pending.iter_mut().rev().take(count) {
            sibling.action = ForkAction::AfterWorkspace(AfterWorkspace {
                env: sibling.state.env.clone(),
                package: next,
                visited: visited.clone(),
            });
            sibling.state = checkpoint.clone();
        }
    }
}
