//! Shorten repeated backtracking over Python-incompatible releases.
//!
//! A unary conflict rules out releases of just one package. On the way
//! back to that package, the solver may decide many others again. If that
//! replay added no dependencies, we can sometimes prove that the *next*
//! unary conflict will cause exactly the same replay.
//!
//! We identify versions that have the same membership in every existing
//! dependency range. Back at the same decision level, excluding part of
//! this class cannot affect another package's propagation as long as a
//! member still satisfies the entire replayed trail. Every term in a
//! learned incompatibility is a Boolean combination of those ranges and
//! unary facts, which have already propagated at that level.
//!
//! Thus narrowing this class preserves whether each old incompatibility is
//! satisfied, inconclusive, or contradicted at every step of the replay.
//! Priorities are unchanged, and ties among registry packages are broken by
//! their discovery order. The next Python rejection depends on the same
//! fixed interpreter version. Its conflict backtracks past the intervening
//! decisions, so we can omit them.
//!
//! In this case, try the next Python rejection before replaying unrelated
//! decisions. Each rejected version still goes through ordinary propagation,
//! conflict recording and reprioritization. Resume ordinary decisions as
//! soon as the proof stops applying.

use pubgrub::{Term, VersionSet};
use rustc_hash::{FxHashMap, FxHashSet};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_preview::PreviewFeature;
use uv_types::InstalledPackagesProvider;

use super::{
    ConflictId, ForkState, Id, PackageSource, RegistryLookup, ResolverState, ResolverVersion,
    UnavailableVersion,
};
use crate::dependency_provider::UvDependencyProvider;
use crate::error::ResolveError;
use crate::preferences::Preferences;
use crate::prioritized_distribution::{IncompatibleDist, IncompatibleSource, IncompatibleWheel};
use crate::pubgrub::{PubGrubPackage, Range};
use crate::resolver::requests::MetadataRequests;

struct Run {
    /// PubGrub actually returned to the predicted level and domain.
    confirmed: bool,
    class: Range<Version>,
    /// The range in which we would search after replaying the decisions.
    remaining: Range<Version>,
    reason: IncompatibleDist,
}

struct Watch {
    package: Id<PubGrubPackage>,
    term: Option<Term<Range<Version>>>,
}

struct Backjump {
    stale_priorities: usize,
    watch: Option<Watch>,
    level: usize,
    package: Id<PubGrubPackage>,
    /// The range at the observed (or predicted) backjump level.
    domain: Range<Version>,
    replayed: bool,
    run: Option<Run>,
}

#[derive(Default)]
pub(super) struct Rejections {
    backjump: Option<Box<Backjump>>,
    unavailable: FxHashMap<Id<PubGrubPackage>, (Range<Version>, UnavailableVersion)>,
}

impl Rejections {
    /// The most recent unconditional rejection of each package in this fork.
    /// PubGrub retains the incompatibility across backjumps. Its derived
    /// exclusion can still disappear from the partial solution, e.g., after
    /// backtracking over a conflict about another package. In that case run
    /// propagation on the package again using the existing incompatibility.
    pub(super) fn reuse(
        &mut self,
        package: Id<PubGrubPackage>,
        versions: &Range<Version>,
        reason: &UnavailableVersion,
    ) -> bool {
        if matches!(
            reason,
            UnavailableVersion::IncompatibleDist(
                IncompatibleDist::Source(IncompatibleSource::RequiresPython(..))
                    | IncompatibleDist::Wheel(IncompatibleWheel::RequiresPython(..))
            )
        ) {
            // Python rejections add a dependency and make a decision.
            return false;
        }
        if let Some((seen, why)) = self.unavailable.get(&package)
            && seen == versions
            && why == reason
        {
            return true;
        }
        self.unavailable
            .insert(package, (versions.clone(), reason.clone()));
        false
    }

    pub(super) fn clear_backjump(&mut self) {
        self.backjump = None;
    }

    /// Check before propagation, while every assignment in the replay is still on the trail.
    pub(super) fn unchanged(&self, state: &ForkState<'_>) -> Option<Id<PubGrubPackage>> {
        let jump = self.backjump.as_ref()?;
        if jump.package != state.next || jump.run.as_ref()?.confirmed {
            return None;
        }
        let watched = jump.watch.as_ref()?;
        (watched.term.as_ref()
            == state
                .pubgrub
                .partial_solution
                .term_intersection_for_package(watched.package))
        .then_some(watched.package)
    }

    /// Conflict reports include intermediate causes. For example, combining two
    /// Python exclusions can produce a unary cause on the interpreter before
    /// the solver learns a unary incompatibility on the depending package.
    ///
    /// Suppose the watched package's term was unchanged from the predicted level
    /// to entry into propagation. Every part of the term was first satisfied at
    /// or below that level. Until the first backjump, propagation can only add
    /// assignments at the current level. For a unary conflict on that package,
    /// a previous satisfier strictly below the current level must therefore be
    /// at or below the predicted level.
    ///
    /// If propagation ends with a backjump on the target to the predicted
    /// level, an initial sequence of unary reports on the watched package can
    /// only be intermediate causes. A real backjump on it, followed by another
    /// backjump, would have left the solver strictly below the predicted level.
    pub(super) fn propagated(
        &mut self,
        state: &mut ForkState<'_>,
        unchanged: Option<Id<PubGrubPackage>>,
        conflicts: impl IntoIterator<Item = (Id<PubGrubPackage>, ConflictId<UvDependencyProvider>)>,
    ) {
        let mut watch = None;
        let mut on_target = None;
        for (affected, incompatibility) in conflicts {
            let unary = {
                let mut packages = state.pubgrub.conflict_packages(&incompatibility);
                packages.next().filter(|_| packages.next().is_none())
            };
            state.record_conflict(affected, None, &incompatibility);
            if unary == Some(state.next) {
                on_target = Some(true);
                if affected != state.next {
                    watch.get_or_insert(affected);
                }
            } else {
                if on_target == Some(true) || unary.is_none() || unary != unchanged {
                    self.clear_backjump();
                }
                watch = unary;
                on_target = Some(false);
            }
        }

        match on_target {
            Some(true) => self.conflict(state, watch),
            Some(false) => self.clear_backjump(),
            None => {}
        }
    }

    #[cold]
    fn conflict(&mut self, state: &ForkState<'_>, watch: Option<Id<PubGrubPackage>>) {
        let id = state.next;

        let solution = &state.pubgrub.partial_solution;
        let Some(Term::Positive(domain)) = solution.term_intersection_for_package(id) else {
            self.clear_backjump();
            return;
        };
        let snapshot = |package| Watch {
            package,
            term: solution.term_intersection_for_package(package).cloned(),
        };
        // Backtracking to the same depth preserves the prefix because the
        // replay consisted entirely of decisions and their propagation.
        let decisions = solution.extract_solution();
        let (lo, hi) = decisions.size_hint();
        let level = if hi == Some(lo) {
            lo
        } else {
            decisions.count()
        };

        // Backtracking retains some cached package priorities. A sibling
        // chosen using an outdated priority may be chosen at a different
        // point in the next replay if its priority was refreshed.
        //
        // Changes to uv's priorities invalidate the prediction. Thus in the
        // interval we are certifying, new queue entries have current priorities.
        // An unchanged count of stale entries proves that none were updated or
        // consumed. Once that count is zero we can avoid scanning the queue for
        // the rest of the prediction.
        let stale_priorities = if self
            .backjump
            .as_ref()
            .is_some_and(|jump| jump.stale_priorities == 0)
        {
            0
        } else {
            solution
                .undecided_packages()
                .filter(|&(id, (priority, _))| {
                    *priority != state.priorities.get(&state.pubgrub.package_store[*id])
                })
                .count()
        };
        if let Some(jump) = &mut self.backjump
            && jump.package == id
            && jump.stale_priorities == stale_priorities
            && jump.level == level
            && !jump.replayed
            && jump.domain == *domain
        {
            let watched = watch.or_else(|| jump.watch.as_ref().map(|w| w.package));
            jump.watch = watched.map(snapshot);
            if let Some(run) = jump.run.as_mut() {
                run.confirmed = true;
            }
            return;
        }
        self.backjump = Some(Box::new(Backjump {
            stale_priorities,
            watch: watch.map(snapshot),
            package: id,
            level,
            domain: domain.clone(),
            replayed: false,
            run: None,
        }));
    }

    pub(super) fn decision(&mut self) {
        if let Some(jump) = &mut self.backjump {
            jump.replayed = true;
            jump.run = None;
        }
    }

    pub(super) fn rejected(
        &mut self,
        state: &ForkState<'_>,
        version: &Version,
        width: &Range<Version>,
        reason: &UnavailableVersion,
    ) {
        if let Some(mut jump) = self.backjump.take()
            && jump.replayed
            && jump.package == state.next
            && jump.start(state, version, width, reason).is_some()
        {
            jump.replayed = false;
            self.backjump = Some(jump);
        }
    }

    /// Try the next rejection only after propagation confirms the predicted backjump.
    pub(super) fn try_next<'index, Installed: InstalledPackagesProvider>(
        &mut self,
        resolver: &ResolverState<Installed>,
        state: &mut ForkState<'index>,
        preferences: &Preferences,
        visited: &mut FxHashSet<PackageName>,
        requests: &'index MetadataRequests,
    ) -> Result<bool, ResolveError> {
        let Some(jump) = &mut self.backjump else {
            return Ok(false);
        };
        let Some(mut run) = jump.run.take() else {
            return Ok(false);
        };
        if !run.confirmed {
            self.clear_backjump();
            return Ok(false);
        }
        let package = &state.pubgrub.package_store[state.next];
        let Some(name) = package.name_no_root() else {
            return Ok(false);
        };
        let Some(ResolverVersion::Unavailable(
            version,
            UnavailableVersion::IncompatibleDist(reason),
        )) = resolver.choose_version_registry(
            package,
            state.next,
            name,
            None,
            &run.remaining,
            preferences,
            &state.env,
            &state.python_requirement,
            &state.pubgrub,
            RegistryLookup::PythonCompatibility,
            visited,
            requests,
        )?
        else {
            return Ok(false);
        };
        if reason != run.reason || !jump.domain.contains(&version) {
            return Ok(false);
        }
        let width =
            state.widen_version_to_gap(&version, &resolver.index, &resolver.installed_packages);
        if !run.exclude(&mut jump.domain, &width) {
            return Ok(false);
        }
        tracing::trace!(
            "Rejecting {}=={version} before replaying decisions",
            state.pubgrub.package_store[state.next]
        );
        jump.run = Some(run);
        state.add_unavailable_version(version, width, UnavailableVersion::IncompatibleDist(reason));
        Ok(true)
    }
}

impl Backjump {
    fn start(
        &mut self,
        state: &ForkState<'_>,
        version: &Version,
        width: &Range<Version>,
        reason: &UnavailableVersion,
    ) -> Option<()> {
        let UnavailableVersion::IncompatibleDist(
            reason @ (IncompatibleDist::Source(IncompatibleSource::RequiresPython(..))
            | IncompatibleDist::Wheel(IncompatibleWheel::RequiresPython(..))),
        ) = reason
        else {
            return None;
        };
        let id = self.package;
        let package = &state.pubgrub.package_store[id];
        if !matches!(
            PackageSource::from_fork(package, &state.fork_urls, &state.fork_indexes),
            PackageSource::Registry(None)
        ) || uv_preview::is_enabled(PreviewFeature::WheelVariants)
        {
            return None;
        }
        let Term::Positive(remaining) = state
            .pubgrub
            .partial_solution
            .term_intersection_for_package(id)?
        else {
            return None;
        };
        let mut class = self.domain.clone();
        let base = package.base_package();
        for dep in state.pubgrub.dependencies(id) {
            if dep.dependent == id {
                // A proxy range linking it to its base has identical sides,
                // even before PubGrub merges dependencies with the same RHS.
                class = if base.as_ref() == Some(&state.pubgrub.package_store[dep.dependency])
                    && dep.dependency_versions == Some(dep.dependent_versions)
                    && dep.dependent_versions.as_singleton().is_none()
                    && dep.dependent_versions.contains(version)
                {
                    class.intersection(dep.dependent_versions)
                } else {
                    // Exclude expanded releases. Learned clauses may refer
                    // to their original, unmerged dependency ranges.
                    class.difference(dep.dependent_versions)
                };
            }
            if dep.dependency == id
                && let Some(incoming) = dep.dependency_versions
            {
                class = if incoming.contains(version) {
                    class.intersection(incoming)
                } else {
                    class.difference(incoming)
                };
            }
        }
        let mut run = Run {
            class,
            remaining: remaining.clone(),
            reason: reason.clone(),
            confirmed: false,
        };
        if !run.exclude(&mut self.domain, width) {
            return None;
        }
        self.run = Some(run);
        Some(())
    }
}

impl Run {
    fn exclude(&mut self, domain: &mut Range<Version>, width: &Range<Version>) -> bool {
        if !domain.intersection(width).subset_of(&self.class) {
            return false;
        }
        let remaining = self.remaining.difference(width);
        if self.class.intersection(&remaining).is_empty() {
            return false;
        }
        self.remaining = remaining;
        self.confirmed = false;
        *domain = domain.difference(width);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prioritized_distribution::PythonRequirementKind;
    use std::error::Error;

    #[test]
    fn must_preserve_a_witness_after_the_last_exclusion() -> Result<(), Box<dyn Error>> {
        let versions = |input: &str| -> Result<Range<Version>, Box<dyn Error>> {
            input
                .split_whitespace()
                .try_fold(Range::empty(), |range, version| {
                    Ok(range.union(&Range::singleton(version.parse()?)))
                })
        };
        let mut run = Run {
            class: versions("2 3")?,
            remaining: versions("2 3 4")?,
            reason: IncompatibleDist::Source(IncompatibleSource::RequiresPython(
                ">=3.13".parse()?,
                PythonRequirementKind::Target,
            )),
            confirmed: true,
        };
        let mut cut = versions("1 2 3 4")?;

        // Widening into another class could affect a clause about version 1.
        assert!(!run.exclude(&mut cut, &versions("1 2")?));
        // Widening into a gap already excluded at the cut is safe.
        assert!(run.exclude(&mut cut, &versions("2 2.5")?));
        assert!(!run.confirmed);

        // Even though 4 is still allowed on the replayed trail, only 3
        // witnesses that the class itself is live.
        assert!(!run.exclude(&mut cut, &versions("3")?));
        assert_eq!(cut, versions("1 3 4")?);
        assert_eq!(run.remaining, versions("3 4")?);
        Ok(())
    }
}
