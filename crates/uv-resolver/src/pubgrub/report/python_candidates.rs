use std::collections::BTreeMap;
use std::ops::Bound;

use itertools::Itertools;
use pubgrub::{DerivationTree, External};
use rustc_hash::FxHashSet;

use uv_pep440::{Operator, Version};
use uv_resolver_types::PackageNodeKind;

use crate::error::ErrorTree;
use crate::fork_urls::ForkUrls;
use crate::pubgrub::report::PubGrubReportFormatter;
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner, PubGrubPython, Range};
use crate::python_requirement::PythonRequirementSource;
use crate::resolver::{UnavailableReason, UnavailableVersion};

impl PubGrubReportFormatter<'_> {
    /// If every matching candidate needs a newer interpreter, the least demanding
    /// release witnesses a lower bound that rules them all out.
    pub(crate) fn explain_python_candidates(
        &self,
        tree: &ErrorTree,
        urls: &ForkUrls,
    ) -> Option<String> {
        if self.python_requirement.source() != PythonRequirementSource::Interpreter {
            return None;
        }
        let DerivationTree::Derived(root) = tree else {
            return None;
        };
        let (left, right) = (root.cause1.as_ref(), root.cause2.as_ref());
        let causes = [(left, right), (right, left)];
        let (package, requested, rejections) =
            causes.into_iter().find_map(|(request, other)| {
                if let DerivationTree::External(External::FromDependencyOf(parent, _, pkg, range)) =
                    request
                    && matches!(&**parent, PubGrubPackageInner::Root(None))
                {
                    Some((pkg, range, other))
                } else {
                    None
                }
            })?;
        let requested = &requested.without_local_version_sentinels();
        if requested.iter().count() != 1 {
            return None;
        }
        let PubGrubPackageInner::Package {
            name,
            kind: PackageNodeKind::Base,
            marker,
        } = &**package
        else {
            return None;
        };
        if !marker.is_true() || urls.get(name).is_some() {
            return None;
        }
        let minimums = minimum_python_by_release(rejections, package)?;
        let (&version, &minimum) = minimums.iter().min_by_key(|(_, minimum)| *minimum)?;
        let installed = self.python_requirement.exact();
        if installed >= minimum || minimums.values().all(|&floor| floor == minimum) {
            return None;
        }

        // Availability here includes releases excluded by a cutoff. Each matching
        // release needs its own Python rejection in this proof. Local labels can
        // no longer be checked against the request after sentinel removal.
        let available = self.available_versions.get(name)?;
        if available.iter().any(|version| !version.local().is_empty())
            || !available
                .iter()
                .filter(|v| requested.contains(*v))
                .eq(minimums.keys().copied())
        {
            return None;
        }
        let request = self.dependency_range(package, requested);
        let relation = if *requested == Range::full() {
            "of"
        } else {
            "matching"
        };
        Some(format!(
            "No available version {relation} {request} supports Python {installed}.\n\
             {package}=={version} has the lowest Python requirement (>={minimum})."
        ))
    }
}

/// Collect only release-specific lower bounds. A different dependency, a mixed
/// rejection reason, or a proof term with a Python upper limit needs its own explanation.
fn minimum_python_by_release<'a>(
    tree: &'a ErrorTree,
    package: &PubGrubPackage,
) -> Option<BTreeMap<&'a Version, &'a Version>> {
    let is_installed =
        |p: &PubGrubPackage| matches!(&**p, PubGrubPackageInner::Python(PubGrubPython::Installed));
    let mut pending = vec![tree];
    let mut shared = FxHashSet::default();
    let mut minimums = BTreeMap::new();
    while let Some(node) = pending.pop() {
        let external = match node {
            DerivationTree::Derived(d) => {
                if d.shared_id.is_none_or(|id| shared.insert(id)) {
                    pending.extend([d.cause1.as_ref(), d.cause2.as_ref()]);
                }
                continue;
            }
            DerivationTree::External(external) => external,
        };
        let (subject, releases, floor) = match external {
            External::FromDependencyOf(subject, releases, python, range)
                if is_installed(python) =>
            {
                let (Bound::Included(floor), Bound::Unbounded) = range.iter().exactly_one().ok()?
                else {
                    return None;
                };
                (subject, releases, floor)
            }
            External::Custom(
                subject,
                releases,
                UnavailableReason::Version(UnavailableVersion::RequiresPython(specifiers)),
            ) => {
                let [specifier] = &**specifiers else {
                    return None;
                };
                if *specifier.operator() != Operator::GreaterThanEqual {
                    return None;
                }
                (subject, releases, specifier.version())
            }
            External::NoVersions(p, _) if p == package || is_installed(p) => continue,
            External::NotRoot(..)
            | External::FromDependencyOf(..)
            | External::NoVersions(..)
            | External::Custom(..) => return None,
        };
        if *floor != floor.only_release()
            || subject != package
            || minimums
                .insert(releases.as_singleton()?, floor)
                .is_some_and(|previous| previous != floor)
        {
            return None;
        }
    }
    Some(minimums)
}
