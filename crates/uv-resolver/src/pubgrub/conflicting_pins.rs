//! A resolution failure where one direct pin rules out another.

use std::fmt::{self, Display};
use std::sync::Arc;

use itertools::Itertools;
use pubgrub::{DerivationTree, External, VersionSet};
use rustc_hash::FxHashMap;

use uv_distribution_types::{Requirement, RequirementScope, RequirementSource};
use uv_normalize::PackageName;
use uv_pep440::{Operator, Version, VersionSpecifier, VersionSpecifiers};
use uv_pep508::RequirementOrigin;
use uv_resolver_types::PackageNodeKind;

use crate::error::{ErrorExternal, ErrorTree};
use crate::pins::FilePins;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, Range};
use crate::resolver::{InMemoryIndex, MetadataResponse};

#[derive(Debug)]
pub(crate) struct ConflictingPins {
    package: PackageName,
    package_pin: VersionSpecifier,
    dependency: PackageName,
    dependency_pin: VersionSpecifier,
    requires: VersionSpecifiers,
}

impl Display for ConflictingPins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            package,
            package_pin,
            dependency,
            dependency_pin,
            requires,
        } = self;
        write!(
            f,
            "You requested {package}{package_pin} and {dependency}{dependency_pin}, \
             but {package}{package_pin} requires {dependency}{}. These versions can't be used together.",
            requires.iter().format(",")
        )
    }
}

impl ConflictingPins {
    /// If the entire proof consists of two direct pins and a dependency between them, explain
    /// the conflict in terms of the three declarations. Check each premise against its source
    /// before displaying it: constraints and overrides also appear as dependencies in the proof.
    pub(crate) fn from_proof(
        tree: &ErrorTree,
        requests: &[Requirement],
        known_versions: &FxHashMap<PackageName, Arc<[Version]>>,
        pins: &FilePins<'_>,
        index: &InMemoryIndex,
    ) -> Option<Self> {
        let mut roots = FxHashMap::default();
        let mut dependency = None;
        for leaf in three_leaves(tree)? {
            let External::FromDependencyOf(from, versions, to, required) = leaf else {
                return None;
            };
            if let PubGrubPackageInner::Root(None) = &**from {
                let specifiers = declared_specifiers(requests, to, required)?;
                let [pin] = &specifiers[..] else {
                    return None;
                };
                if pin.operator() != &Operator::Equal {
                    return None;
                }
                roots.insert(to, (required, pin));
            } else if dependency.replace((from, versions, to, required)).is_some() {
                return None;
            }
        }

        let (from, versions, to, required) = dependency?;
        let &(from_range, from_pin) = roots.get(from)?;
        let &(to_range, to_pin) = roots.get(to)?;
        // A public pin like `==1.0` also admits local versions. The edge has to rule out the
        // entire request for these three declarations to explain the conflict on their own.
        if from == to || !from_range.subset_of(versions) || !to_range.is_disjoint(required) {
            return None;
        }

        // An override can give two builds the same effective dependency even when their
        // metadata differs. One build's metadata cannot explain such a merged edge.
        let name = from.name()?;
        if !matches_only_exact_version(from_pin, known_versions.get(name)?) {
            return None;
        }

        // Use the metadata selected for this solve, including user-supplied dependency metadata.
        let (_, id) = pins.dist_and_id(name, from_pin.version())?;
        let response = index.distributions().get(id)?;
        let MetadataResponse::Found(archive) = response.as_ref() else {
            return None;
        };
        let declared = declared_specifiers(&archive.metadata.requires_dist, to, required)?;

        Some(Self {
            package: name.clone(),
            package_pin: from_pin.clone(),
            dependency: to.name()?.clone(),
            dependency_pin: to_pin.clone(),
            requires: declared.clone(),
        })
    }
}

/// Check an equality pin against the fork's sorted, deduplicated versions.
fn matches_only_exact_version(pin: &VersionSpecifier, versions: &[Version]) -> bool {
    let Ok(position) = versions.binary_search(pin.version()) else {
        return false;
    };
    // Any other matches are local builds that sort immediately after the public version.
    versions
        .get(position + 1)
        .is_none_or(|next| !pin.contains(next))
}

/// Match a proof edge to a unique, unconditional registry requirement.
fn declared_specifiers<'a>(
    requirements: &'a [Requirement],
    package: &PubGrubPackage,
    required: &Range<Version>,
) -> Option<&'a VersionSpecifiers> {
    let PubGrubPackageInner::Package {
        name,
        kind: PackageNodeKind::Base,
        marker,
    } = &**package
    else {
        return None;
    };
    let requirement = requirements
        .iter()
        .filter(|requirement| requirement.name == *name)
        .exactly_one()
        .ok()?;
    // Groups in a pyproject without a named project have global scope when flattened.
    match requirement.origin {
        None | Some(RequirementOrigin::File(_)) => {}
        Some(
            RequirementOrigin::Project(..)
            | RequirementOrigin::Group(..)
            | RequirementOrigin::Workspace,
        ) => return None,
    }
    let RequirementSource::Registry { specifier, .. } = &requirement.source else {
        return None;
    };
    (marker.is_true()
        && requirement.marker.is_true()
        && requirement.scope == RequirementScope::Global
        && requirement.extras.is_empty()
        && requirement.groups.is_empty()
        && Range::from(specifier.clone()) == *required)
        .then_some(specifier)
}

/// Extract three premises regardless of the order of deduction. Leave shared steps and
/// their numbered references to the full reporter.
fn three_leaves(tree: &ErrorTree) -> Option<[&ErrorExternal; 3]> {
    let DerivationTree::Derived(last) = tree else {
        return None;
    };
    let ((DerivationTree::External(leaf), DerivationTree::Derived(prior))
    | (DerivationTree::Derived(prior), DerivationTree::External(leaf))) =
        (last.cause1.as_ref(), last.cause2.as_ref())
    else {
        return None;
    };
    if last.shared_id.is_some() || prior.shared_id.is_some() {
        return None;
    }
    let (DerivationTree::External(left), DerivationTree::External(right)) =
        (prior.cause1.as_ref(), prior.cause2.as_ref())
    else {
        return None;
    };
    Some([leaf, left, right])
}

#[cfg(test)]
mod tests {
    use super::matches_only_exact_version;

    #[test]
    fn public_pin_also_matches_a_local_build() -> Result<(), Box<dyn std::error::Error>> {
        let public = "==1.0".parse()?;
        let versions = ["1".parse()?, "1+cpu".parse()?, "1.post1".parse()?];
        assert!(matches_only_exact_version(&public, &versions[..1]));
        assert!(!matches_only_exact_version(&public, &versions));
        assert!(matches_only_exact_version(&"==1+cpu".parse()?, &versions));
        Ok(())
    }
}
