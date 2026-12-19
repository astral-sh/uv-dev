use std::cell::LazyCell;
use std::collections::BTreeSet;
use std::iter;

use rustc_hash::FxHashSet;

use uv_normalize::ExtraName;
use uv_pep508::MarkerTree;
use uv_resolver_types::UniversalMarker;

use super::{Dependency, DependencyContext, Lock, Package, PackageIndex, PackageMarkers, Source};

impl Lock {
    /// Return whether both locks select the same packages and dependency edges in each
    /// environment. A change to a declaration can require rewriting the saved metadata
    /// even when the resolution is unchanged.
    pub(super) fn has_same_graph(&self, other: &Self) -> bool {
        // Validation checks manifest inputs and group settings when the lock records them.
        // A fresh resolution can drop unused constraints or add group settings to a legacy
        // lock without changing the graph.
        if self.requires_python.range() != other.requires_python.range()
            || self.supported_environments != other.supported_environments
            || self.required_environments != other.required_environments
            || self.conflicts.iter().collect::<BTreeSet<_>>()
                != other.conflicts.iter().collect::<BTreeSet<_>>()
            || self.packages.len() != other.packages.len()
        {
            return false;
        }

        // A tighter bound on one platform can split a fork without changing its selections.
        // Keep conflict predicates when combining the environments that select each package.
        // An empty fork list covers the entire supported Python range.
        let python = self.requires_python.to_marker_tree();
        let coverage = |forks: &[UniversalMarker]| {
            forks
                .iter()
                .copied()
                .map(UniversalMarker::combined)
                .reduce(MarkerTree::or)
                .unwrap_or(python)
        };
        if coverage(&self.fork_markers) != coverage(&other.fork_markers) {
            return false;
        }

        let reachable = LazyCell::new(|| self.graph_reachability());
        // `Lock::new` sorts packages by name, version and source.
        for (index, (left, right)) in self.packages.iter().zip(&other.packages).enumerate() {
            if left.id != right.id || coverage(&left.fork_markers) != coverage(&right.fork_markers)
            {
                return false;
            }

            let sections = self.dependency_sections(left);
            if sections != other.dependency_sections(right) {
                return false;
            }
            for context in iter::once(DependencyContext::Production).chain(sections) {
                let before = context.dependencies(left);
                let after = context.dependencies(right);
                if before == after {
                    continue;
                }
                // A lock can omit platform conditions already implied by the parent section.
                // Keep conflict predicates on the edges. Without a known parent condition,
                // compare the full edge markers so we cannot hide a changed dependency.
                let parent = reachable
                    .get(&(PackageIndex(index), context))
                    .copied()
                    .unwrap_or(MarkerTree::TRUE)
                    .without_extras();
                if self.edge_markers(before, parent) != other.edge_markers(after, parent) {
                    return false;
                }
            }
        }
        true
    }

    /// Workspace extras and groups can be selected directly, even when empty.
    /// On other packages, incoming edges record which extras were requested.
    fn dependency_sections<'a>(&self, package: &'a Package) -> FxHashSet<DependencyContext<'a>> {
        let is_member = self.is_workspace_member(package);
        let extras = package
            .optional_dependencies
            .keys()
            .filter(|extra| is_member || package.has_extra_payload(extra))
            .map(DependencyContext::Extra);
        let groups = package
            .dependency_groups
            .keys()
            .map(DependencyContext::Group);
        let mut sections = extras.chain(groups).collect::<FxHashSet<_>>();
        if is_member {
            let metadata = &package.metadata;
            sections.extend(metadata.provides_extra.iter().map(DependencyContext::Extra));
            sections.extend(
                metadata
                    .dependency_groups
                    .keys()
                    .map(DependencyContext::Group),
            );
        }
        sections
    }

    /// Combine partitions of an edge within one production, extra or group section.
    fn edge_markers<'a>(
        &self,
        dependencies: &'a [Dependency],
        parent: MarkerTree,
    ) -> PackageMarkers<'a> {
        let mut markers = PackageMarkers::default();
        for dependency in dependencies {
            let marker = parent.and(dependency.complexified_marker.combined());
            if marker.is_false() {
                continue;
            }
            // A request for an extra also selects the base package. Compare them
            // separately so splitting an edge by platform cannot change its meaning.
            markers.merge(&dependency.package_id, None, marker);
            let target = self.package(dependency.index);
            for extra in &dependency.extra {
                if target.records_graph_extra(extra) {
                    markers.merge(&dependency.package_id, Some(extra), marker);
                }
            }
        }
        markers
    }
}

impl Package {
    /// Regular locks omit empty registry extras, including requests from transitive
    /// packages whose declarations are unavailable when projecting the lock.
    fn records_graph_extra(&self, extra: &ExtraName) -> bool {
        !matches!(self.id.source, Source::Registry(_)) || self.has_extra_payload(extra)
    }
}
