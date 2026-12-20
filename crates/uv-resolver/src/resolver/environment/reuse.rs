//! Extra combinations can require solving the same external requirements many times.
//!
//! After solving one subtree, look for siblings that only turn off redundant extras.
//! Siblings must share their initial PubGrub state and region, emit the same ordered
//! requirements, split in the same places and see the same candidate policy and pins.
//! Check the entire subtree. Conflicts, new pins or exceeding a bookkeeping limit
//! stop the trial. A cache miss leaves the pending sibling in place as usual.
//!
//! For each match, extend the solution graph exactly in stack order. Record the
//! original fork markers and omit only edges incident to an absent project extra.
//! This also preserves the partitions used when reading back the lock.
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rustc_hash::FxHashSet;
use uv_distribution_types::IndexUrl;
use uv_normalize::{ExtraName, PackageName};
use uv_pep440::Version;
use uv_pep508::MarkerTree;
use uv_pypi_types::{ConflictItem, Conflicts};

use super::super::{
    ForkAction, ForkState, PackageNodeKind, PendingFork, PubGrubDependency, PubGrubPackage,
    PubGrubPackageInner, Resolution,
};
use super::{Kind, ResolverEnvironment};
use crate::resolution::{Contribution, ResolutionGraphBuilder};

#[derive(Clone, Default)]
struct Prefix {
    direct: Vec<PubGrubDependency>,
    external: bool,
}

struct Trial<'i> {
    root: Weak<ForkState<'i>>,
    env: ResolverEnvironment,
    dependencies: Vec<PubGrubDependency>,
    older_pending: usize,
    essential: FxHashSet<ExtraName>,
    prefix: Rc<Prefix>,
    checkpoints: Vec<(Weak<ForkState<'i>>, Rc<Prefix>)>,
    leaves: Vec<(ResolverEnvironment, Contribution)>,
    edges: usize,
}

pub(in crate::resolver) struct Reuse<'i> {
    project: PackageName,
    protected: FxHashSet<ExtraName>,
    seen: FxHashSet<(PackageName, Version, Option<IndexUrl>, MarkerTree)>,
    active: Option<Trial<'i>>,
    disabled: bool,
    cache: Vec<Trial<'i>>,
}

impl<'i> Reuse<'i> {
    #[inline(never)]
    pub(in crate::resolver) fn new<'s>(
        project: Option<&PackageName>,
        members: usize,
        conflicts: &Conflicts,
        publish_pins: bool,
        scoped: impl Iterator<Item = &'s ConflictItem>,
    ) -> Option<Box<Self>> {
        let project = project?;
        if !publish_pins
            || members != 1
            || conflicts.is_empty()
            || !conflicts.iter().all(|set| {
                set.iter()
                    .all(|i| i.package() == project && (i.extra().is_some() || i.group().is_some()))
            })
        {
            return None;
        }
        Some(Box::new(Self {
            project: project.clone(),
            protected: scoped
                .filter(|i| i.package() == project)
                .filter_map(ConflictItem::extra)
                .cloned()
                .collect(),
            seen: FxHashSet::default(),
            active: None,
            cache: Vec::new(),
            disabled: false,
        }))
    }

    /// Track which project extras contributed recursively expanded self-requirements.
    pub(in crate::resolver) fn protected_extras(
        &mut self,
        package: &PubGrubPackage,
    ) -> Option<&mut FxHashSet<ExtraName>> {
        (package.name() == Some(&self.project)).then_some(&mut self.protected)
    }

    #[inline(never)]
    pub(in crate::resolver) fn cancel(&mut self) {
        self.active = None;
    }

    #[inline(never)]
    pub(in crate::resolver) fn start(&mut self, next: &PendingFork<'i>, older_pending: usize) {
        if self.disabled {
            return;
        }
        let checkpoint = Rc::downgrade(&next.state);
        let parent = &next.state.pubgrub.package_store[next.state.next];
        if let Some(trial) = &mut self.active {
            // A list of otherwise redundant requirements can cause a split just
            // by grouping two differently marked requirements for one name.
            if parent.name() == Some(&self.project)
                && let Some(owner) = parent.extra()
            {
                trial.essential.insert(owner.clone());
            }
            // The pending stack still contains the older siblings. All children of a
            // checkpoint see the same direct requirements up to the split.
            debug_assert!(older_pending >= trial.older_pending);
            if let Some((_, prefix)) = trial
                .checkpoints
                .iter()
                .find(|(c, _)| c.ptr_eq(&checkpoint))
            {
                Rc::clone_from(&mut trial.prefix, prefix);
            } else if trial.checkpoints.len() < 64 {
                trial
                    .checkpoints
                    .push((checkpoint, Rc::clone(&trial.prefix)));
            } else {
                self.cancel();
                return;
            }
            if let ForkAction::Dependencies { fork, .. } = &next.action {
                self.observe(parent, &fork.dependencies);
            }
            return;
        }

        let ForkAction::Dependencies { fork, .. } = &next.action else {
            return;
        };
        if !matches!(&**parent, PubGrubPackageInner::Root(_)) {
            return;
        }
        let mut base = false;
        for dep in &fork.dependencies {
            if dep.package.name() != Some(&self.project) {
                return;
            }
            match &*dep.package {
                PubGrubPackageInner::Package {
                    kind: PackageNodeKind::Base,
                    marker: MarkerTree::TRUE,
                    ..
                } => base = true,
                PubGrubPackageInner::Extra {
                    marker: MarkerTree::TRUE,
                    ..
                }
                | PubGrubPackageInner::Group {
                    marker: MarkerTree::TRUE,
                    ..
                } => {}
                PubGrubPackageInner::System(_)
                | PubGrubPackageInner::Python(_)
                | PubGrubPackageInner::Root(_)
                | PubGrubPackageInner::Group { .. }
                | PubGrubPackageInner::Extra { .. }
                | PubGrubPackageInner::Marker { .. }
                | PubGrubPackageInner::Package { .. } => return,
            }
        }
        if base {
            self.active = Some(Trial {
                root: checkpoint,
                env: fork.env.clone(),
                dependencies: fork.dependencies.clone(),
                older_pending,
                essential: FxHashSet::default(),
                prefix: Rc::default(),
                checkpoints: Vec::new(),
                leaves: Vec::new(),
                edges: 0,
            });
        }
    }

    #[inline(never)]
    pub(in crate::resolver) fn observe(
        &mut self,
        parent: &PubGrubPackage,
        deps: &[PubGrubDependency],
    ) {
        let Some(trial) = &mut self.active else {
            return;
        };
        let prefix = Rc::make_mut(&mut trial.prefix);
        if parent.name() != Some(&self.project) {
            prefix.external = true;
            if deps.iter().any(|d| d.package.name() == Some(&self.project)) {
                self.cancel();
            }
            return;
        }
        if prefix.external {
            self.cancel();
            return;
        }
        for d in deps {
            if d.package.name() == Some(&self.project) {
                if d.package.extra().is_some() && d.package.extra() != parent.extra() {
                    self.cancel();
                    return;
                }
            } else if !prefix.direct.contains(d) {
                // Retain the owner of every first occurrence. This preserves the
                // introduction order used for priorities, including virtual packages.
                if let Some(owner) = parent.extra() {
                    trial.essential.insert(owner.clone());
                }
                if prefix.direct.len() >= 256 {
                    self.cancel();
                    return;
                }
                prefix.direct.push(d.clone());
            }
        }
    }

    #[inline(never)]
    pub(in crate::resolver) fn record(
        &mut self,
        solution: &Resolution<'_>,
    ) -> Option<&mut Contribution> {
        if self.disabled {
            return None;
        }
        if let Some(marker) = solution.env.fork_markers() {
            // Completing a fork publishes pins to subsequent solves. Require every
            // pin predicate to have been seen before the representative subtree.
            let mut changed = false;
            for (p, v) in &solution.nodes {
                changed |= self
                    .seen
                    .insert((p.name.clone(), v.clone(), p.index.clone(), marker));
            }
            if changed {
                self.cache.clear();
                self.cancel();
                if self.seen.len() > 16_384 {
                    self.disabled = true;
                    self.seen = FxHashSet::default();
                }
                return None;
            }
        } else {
            self.cancel();
            return None;
        }
        let trial = self.active.as_ref()?;
        let matches = match (&trial.env.kind, &solution.env.kind) {
            (
                Kind::Universal {
                    include, exclude, ..
                },
                Kind::Universal {
                    include: yes,
                    exclude: no,
                    ..
                },
            ) => include == yes && exclude == no,
            (Kind::Specific { .. }, _) | (_, Kind::Specific { .. }) => false,
        };
        if !matches || trial.leaves.len() >= 128 || trial.edges + solution.edges.len() > 65_536 {
            self.cancel();
            return None;
        }
        let trial = self.active.as_mut()?;
        trial.edges += solution.edges.len();
        trial.leaves.push((
            solution.env.clone(),
            Contribution::with_capacity(solution.edges.len()),
        ));
        trial.leaves.last_mut().map(|(_, edges)| edges)
    }

    #[inline(never)]
    pub(in crate::resolver) fn complete(
        &mut self,
        pending: &mut Vec<PendingFork<'i>>,
        out: &mut ResolutionGraphBuilder<'_>,
    ) {
        let mut skip = 0;
        let mut leaves = 0;
        if let Some(mut trial) = self.active.take_if(|t| t.older_pending == pending.len())
            && pending
                .last()
                .is_some_and(|p| std::ptr::eq(trial.root.as_ptr(), Rc::as_ptr(&p.state)))
            && let Kind::Universal { include, .. } = &trial.env.kind
            && include.iter().any(|i| {
                i.extra()
                    .is_some_and(|e| !trial.essential.contains(e) && !self.protected.contains(e))
            })
        {
            trial.checkpoints = Vec::new();
            trial.prefix = Rc::default();
            self.cache.retain(|t| t.root.strong_count() > 0);
            let mut total = trial.edges + self.cache.iter().map(|t| t.edges).sum::<usize>();
            while total > 131_072 || self.cache.len() >= 16 {
                total -= self.cache.remove(0).edges;
            }
            self.cache.push(trial);
        }
        for next in pending.iter().rev() {
            let Some(index) = self.cache.iter().rposition(|trial| {
                trial.repeat_if_covered(next, &self.project, &self.protected, out)
            }) else {
                break;
            };
            leaves += self.cache[index].leaves.len();
            self.cache[index..].rotate_left(1);
            skip += 1;
        }
        if skip > 0 {
            pending.truncate(pending.len() - skip);
            tracing::debug!("Covered {skip} consecutive forks with {leaves} completions");
        }
    }
}

impl<'i> Trial<'i> {
    #[inline(never)]
    fn repeat_if_covered(
        &self,
        next: &PendingFork<'i>,
        project: &PackageName,
        protected: &FxHashSet<ExtraName>,
        out: &mut ResolutionGraphBuilder<'_>,
    ) -> bool {
        if !std::ptr::eq(self.root.as_ptr(), Rc::as_ptr(&next.state)) {
            return false;
        }
        let ForkAction::Dependencies { fork, .. } = &next.action else {
            return false;
        };
        let Kind::Universal {
            markers,
            include,
            exclude,
            ..
        } = &self.env.kind
        else {
            return false;
        };
        let Kind::Universal {
            markers: other,
            include: yes,
            exclude: no,
            ..
        } = &fork.env.kind
        else {
            return false;
        };
        if markers != other
            || yes.len() >= include.len()
            || yes.len() + no.len() != include.len() + exclude.len()
            || !yes.iter().all(|i| include.contains(i))
            || !exclude.iter().all(|i| no.contains(i))
        {
            return false;
        }
        let Some(omit) = include
            .iter()
            .filter(|i| !yes.contains(*i))
            .map(|i| {
                i.extra().filter(|e| {
                    no.contains(i) && !self.essential.contains(*e) && !protected.contains(*e)
                })
            })
            .collect::<Option<FxHashSet<_>>>()
        else {
            return false;
        };
        let retained = self
            .dependencies
            .iter()
            .filter(|dep| dep.package.extra().is_none_or(|e| !omit.contains(e)));
        if !retained.eq(&fork.dependencies) {
            return false;
        }
        for (leaf, edges) in &self.leaves {
            let mut env = leaf.clone();
            if let Kind::Universal {
                include, exclude, ..
            } = &mut env.kind
            {
                Arc::clone_from(include, yes);
                Arc::clone_from(exclude, no);
            }
            out.repeat(
                project,
                &omit,
                edges,
                env.try_universal_markers().expect("universal subtree"),
            );
        }

        true
    }
}
