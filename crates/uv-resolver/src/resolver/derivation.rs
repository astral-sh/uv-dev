use pubgrub::{Id, State};
use rustc_hash::{FxHashMap, FxHashSet};

use uv_distribution_types::{DerivationChain, DerivationStep};
use uv_pep440::Version;

use crate::dependency_provider::UvDependencyProvider;
use crate::pubgrub::PubGrubPackage;

/// Build a [`DerivationChain`] from the pubgrub state, which is available in `uv-resolver`, but not
/// in `uv-distribution-types`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub(crate) struct DerivationChainBuilder;

impl DerivationChainBuilder {
    /// Compute a [`DerivationChain`] from the current PubGrub state.
    ///
    /// This is used to construct a derivation chain upon resolution failure.
    pub(crate) fn from_state(
        id: Id<PubGrubPackage>,
        version: &Version,
        state: &State<UvDependencyProvider>,
    ) -> Option<DerivationChain> {
        let solution: FxHashMap<_, _> = state.partial_solution.extract_solution().collect();
        let mut visited = FxHashSet::default();
        let mut path = Vec::new();

        // Follow incoming dependencies in their original order. Stop at the
        // first path to the root. A CLI input can make this path arbitrarily deep.
        let mut stack = vec![(id, version, state.dependencies(id), 0)];
        while let Some((id, version, edges, checkpoint)) = stack.last_mut() {
            let Some(edge) = edges.next() else {
                path.truncate(*checkpoint);
                stack.pop();
                continue;
            };
            if *id != edge.dependency {
                continue;
            }
            let Some(range) = edge.dependency_versions else {
                continue;
            };
            if !range.contains(*version) {
                continue;
            }
            let Some(parent_version) = solution.get(&edge.dependent) else {
                continue;
            };

            // An ancestor's version always comes from the same solution.
            // Visiting it once explores all of its possible parents, even
            // when two paths meet or a dependency leads back to itself.
            let parent_id = edge.dependent;
            if !visited.insert(parent_id) {
                continue;
            }
            let parent = &state.package_store[parent_id];
            let child = &state.package_store[edge.dependency];
            let checkpoint = path.len();

            if parent.name_no_root() != child.name_no_root() {
                let Some(name) = parent.name_no_root() else {
                    return Some(path.into_iter().rev().collect());
                };
                path.push(DerivationStep::new(
                    name.clone(),
                    parent.extra().cloned(),
                    parent.group().cloned(),
                    Some(parent_version.clone()),
                    range.encoded_versions().clone(),
                ));
            }
            stack.push((
                parent_id,
                parent_version,
                state.dependencies(parent_id),
                checkpoint,
            ));
        }
        None
    }
}
