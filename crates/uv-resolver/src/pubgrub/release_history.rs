//! Explain a release history by grouping the routes that reach the same rejected requirement.

use std::ops::{Bound, Range as Span};
use std::ptr;

use indexmap::IndexMap;
use itertools::Itertools;
use pubgrub::{DerivationTree, External, Ranges};
use rustc_hash::{FxHashMap, FxHashSet};

use uv_normalize::PackageName;
use uv_pep440::{
    Version, VersionSpecifier, VersionSpecifiers, display_version_ranges,
    strip_local_version_sentinels,
};
use uv_pep508::MarkerEnvironment;
use uv_platform_tags::{IncompatibleTag, Tags};

use crate::error::ErrorTree;
use crate::prioritized_distribution::{IncompatibleDist, IncompatibleWheel};
use crate::pubgrub::{PubGrubPackage, PubGrubPackageInner};
use crate::resolver::{UnavailableReason, UnavailableVersion};

const MAX_DEFAULT_ROWS: usize = 8;

type Versions = Ranges<Version>;

#[derive(Debug)]
pub(crate) struct ReleaseHistory {
    request: String,
    package: PackageName,
    /// Each group has its own terminal requirement, including the version specifier.
    groups: IndexMap<String, Group>,
}

#[derive(Debug)]
struct Group {
    target: String,
    rows: Vec<Row>,
}

#[derive(Debug)]
struct Row {
    releases: String,
    dependency: PackageName,
    pin: Version,
}

#[derive(Clone, Copy, PartialEq)]
enum Fact<'a> {
    Requires(&'a PackageName, &'a Versions),
    Rejected(IncompatibleTag),
    Missing,
}

/// Consecutive listed releases for which an external proof fact applies.
struct Run<'a> {
    span: Span<usize>,
    fact: Fact<'a>,
}

struct Listing<'a> {
    versions: &'a [Version],
    runs: Vec<Run<'a>>,
}

impl<'a> Listing<'a> {
    fn new(versions: &'a [Version], facts: Vec<(&Versions, Fact<'a>)>) -> Option<Self> {
        let mut runs = vec![];
        for (range, fact) in facts {
            for bounds in range.iter() {
                let span = positions(versions, bounds);
                if span.is_empty() {
                    continue;
                }
                // A NoVersions premise can also reflect a policy that excluded real releases.
                if fact == Fact::Missing {
                    return None;
                }
                runs.push(Run { span, fact });
            }
        }
        runs.sort_unstable_by_key(|run| run.span.start);
        runs.dedup_by(|next, prev| {
            if next.span.start <= prev.span.end && prev.fact == next.fact {
                prev.span.end = prev.span.end.max(next.span.end);
                true
            } else {
                false
            }
        });
        // Overlapping requirements can be needed together. Let the full proof explain them.
        if runs
            .windows(2)
            .any(|pair| pair[1].span.start < pair[0].span.end)
        {
            return None;
        }
        Some(Self { versions, runs })
    }

    fn select(&self, required: &Versions) -> Option<Span<usize>> {
        let bounds = required.iter().exactly_one().ok()?;
        let span = positions(self.versions, bounds);
        (!span.is_empty()).then_some(span)
    }

    fn at(&self, index: usize) -> Option<&Run<'a>> {
        let run = self
            .runs
            .get(self.runs.partition_point(|run| run.span.end <= index))?;
        run.span.contains(&index).then_some(run)
    }

    fn uniform(&self, span: &Span<usize>) -> Option<Fact<'a>> {
        let run = self.at(span.start)?;
        (span.end <= run.span.end).then_some(run.fact)
    }
}

fn positions(versions: &[Version], (lo, hi): (Bound<&Version>, Bound<&Version>)) -> Span<usize> {
    let first = match lo {
        Bound::Unbounded => 0,
        Bound::Included(v) => versions.partition_point(|version| version < v),
        Bound::Excluded(v) => versions.partition_point(|version| version <= v),
    };
    let end = match hi {
        Bound::Unbounded => versions.len(),
        Bound::Included(v) => versions.partition_point(|version| version <= v),
        Bound::Excluded(v) => versions.partition_point(|version| version < v),
    };
    first..end
}

fn name(package: &PubGrubPackage) -> Option<&PackageName> {
    match &**package {
        PubGrubPackageInner::Package { name, kind, .. }
            if kind.is_base() && package.marker().is_true() =>
        {
            Some(name)
        }
        _ => None,
    }
}

/// Only quote specifiers that round-trip with the same bounds and pin semantics.
fn specifiers(range: &Versions) -> Option<VersionSpecifiers> {
    if *range == Versions::full() {
        return Some(VersionSpecifiers::empty());
    }
    let display = display_version_ranges(&strip_local_version_sentinels(range)).to_string();
    let parsed = display.parse::<VersionSpecifiers>().ok()?;
    (Versions::from(parsed.clone()) == *range).then_some(parsed)
}

impl ReleaseHistory {
    /// Check that every listed release matching the request has a complete route
    /// through a specific pin to a rejected range. This lets the table explain
    /// why changing releases cannot avoid the failure.
    pub(crate) fn from_proof<'a>(
        tree: &'a ErrorTree,
        tags: &Tags,
        inventory: impl Fn(&PackageName) -> Option<&'a [Version]>,
    ) -> Option<Self> {
        let mut pending = vec![tree];
        let mut seen = FxHashSet::default();
        let mut root: Option<(&PackageName, &Versions)> = None;
        let mut facts: FxHashMap<_, Vec<_>> = FxHashMap::default();
        while let Some(node) = pending.pop() {
            if !seen.insert(ptr::from_ref(node)) {
                continue;
            }
            let (package, versions, fact) = match node {
                DerivationTree::Derived(step) => {
                    pending.extend([step.cause1.as_ref(), step.cause2.as_ref()]);
                    continue;
                }
                DerivationTree::External(External::FromDependencyOf(p, versions, d, required)) => {
                    let dep = name(d)?;
                    let required = required.encoded_versions();
                    if matches!(&**p, PubGrubPackageInner::Root(None)) {
                        let request = (dep, required);
                        if root.is_some_and(|other| other != request) {
                            return None;
                        }
                        root = Some(request);
                        continue;
                    }
                    (p, versions, Fact::Requires(dep, required))
                }
                DerivationTree::External(External::NoVersions(p, versions)) => {
                    (p, versions, Fact::Missing)
                }
                DerivationTree::External(External::Custom(
                    p,
                    versions,
                    UnavailableReason::Version(UnavailableVersion::IncompatibleDist(
                        IncompatibleDist::Wheel(IncompatibleWheel::Tag(tag)),
                    )),
                )) => (p, versions, Fact::Rejected(*tag)),
                DerivationTree::External(External::Custom(..) | External::NotRoot(..)) => {
                    return None;
                }
            };
            facts
                .entry(name(package)?)
                .or_default()
                .push((versions.encoded_versions(), fact));
        }

        let (app, requested) = root?;
        if facts.len() < 3 || facts.get(app)?.len() < 2 {
            return None;
        }
        let mut listings = FxHashMap::default();
        for (package, evidence) in facts {
            listings.insert(package, Listing::new(inventory(package)?, evidence)?);
        }

        let releases = listings.get(app)?;
        let mut matching = releases.select(requested)?;
        let mut groups = IndexMap::new();
        while !matching.is_empty() {
            let run = releases.at(matching.start)?;
            let Fact::Requires(via, pin) = run.fact else {
                return None;
            };
            let middle = listings.get(via)?;
            let pinned = middle.select(pin)?;
            let [actual] = &middle.versions[pinned.clone()] else {
                return None;
            };
            if Versions::from(VersionSpecifier::equals_version(actual.clone())) != *pin {
                return None;
            }
            let Fact::Requires(package, required) = middle.uniform(&pinned)? else {
                return None;
            };
            let leaf = listings.get(package)?;
            let Fact::Rejected(reason) = leaf.uniform(&leaf.select(required)?)? else {
                return None;
            };
            let target = wheel_target(reason, tags)?;
            let group = groups
                .entry(format!("{package}{}", specifiers(required)?))
                .or_insert_with(|| Group {
                    target,
                    rows: vec![],
                });

            let end = run.span.end.min(matching.end);
            let first = &releases.versions[matching.start];
            let last = &releases.versions[end - 1];
            group.rows.push(Row {
                releases: if first == last {
                    first.to_string()
                } else {
                    format!("{first}–{last}")
                },
                dependency: via.clone(),
                pin: actual.clone(),
            });
            matching.start = end;
        }
        if !groups.values().any(|group| group.rows.len() > 1) {
            return None;
        }
        Some(Self {
            request: format!("{app}{}", specifiers(requested)?),
            package: app.clone(),
            groups,
        })
    }

    pub(crate) fn render(&self, env: &MarkerEnvironment) -> String {
        let system = match env.platform_system() {
            "Darwin" => "macOS",
            other => other,
        };
        let mut lines = vec![format!(
            "You require {} for {} {} on {system} ({}).",
            self.request,
            env.platform_python_implementation(),
            env.python_version(),
            env.platform_machine()
        )];
        if self.groups.len() > 1 {
            lines.push(format!(
                "These dependency failures rule out every matching {} release.",
                self.package
            ));
        }
        for (required, group) in &self.groups {
            if self.groups.len() > 1 {
                lines.push(String::new());
            }
            let subject = if self.groups.len() == 1 {
                "Every matching release"
            } else {
                "Every release in this table"
            };
            let via = group
                .rows
                .iter()
                .map(|row| &row.dependency)
                .dedup()
                .exactly_one()
                .ok();
            let column = via.map_or("Pinned dependency", PackageName::as_str);
            lines.push(if let Some(via) = via {
                format!("{subject} pins a version of {via} that requires {required}.")
            } else {
                format!("{subject} requires {required} through the pinned dependency shown below.")
            });
            lines.push(format!(
                "For that requirement, uv found no usable wheel matching {}.",
                group.target
            ));

            // Abbreviate mappings only when every row follows the same route to the failure.
            // The full table still lets users locate the pin for an individual release.
            let abbreviated = self.groups.len() == 1
                && via.is_some()
                && group.rows.len() > MAX_DEFAULT_ROWS
                && !tracing::enabled!(tracing::Level::DEBUG);
            lines.push(String::new());
            group.write_table(&mut lines, &self.package, via, column, abbreviated);
            if abbreviated {
                lines.push(format!(
                    "\nRun with `-v` to see which version each {} release pins.",
                    self.package
                ));
            }
        }
        lines.join("\n")
    }
}

impl Group {
    fn write_table(
        &self,
        lines: &mut Vec<String>,
        app: &PackageName,
        via: Option<&PackageName>,
        column: &str,
        abbreviated: bool,
    ) {
        let header = format!("{app} releases");
        let width = self
            .rows
            .iter()
            .map(|row| row.releases.chars().count())
            .fold(header.len(), usize::max)
            // Keep a single long version from forcing extra padding on every row.
            .min(32);
        lines.push(format!("  {header:width$}  {column}"));
        for (index, row) in self.rows.iter().enumerate() {
            if abbreviated && index > 0 && index + 1 < self.rows.len() {
                if index == 1 {
                    lines.push(format!("  {:width$}  …", "…"));
                }
                continue;
            }
            let releases = &row.releases;
            let pin = if via.is_some() {
                row.pin.to_string()
            } else {
                format!("{}=={}", row.dependency, row.pin)
            };
            lines.push(format!("  {releases:width$}  {pin}"));
        }
    }
}

/// Describe the unsatisfied tag requirement. Some files in a release can
/// match the target tags yet be unusable for other reasons, such as a yank.
fn wheel_target(tag: IncompatibleTag, tags: &Tags) -> Option<String> {
    Some(match tag {
        IncompatibleTag::Abi => format!(
            "the target Python and ABI tags (e.g., `{}-{}`)",
            tags.python_tag()?,
            tags.abi_tag()?
        ),
        IncompatibleTag::AbiPythonVersion => "this Python version".to_string(),
        IncompatibleTag::FreethreadedAbi => "the free-threaded Python ABI".to_string(),
        IncompatibleTag::Platform => {
            format!("the target platform (e.g., `{}`)", tags.platform_tag()?)
        }
        IncompatibleTag::Python => {
            format!("the target Python tags (e.g., `{}`)", tags.python_tag()?)
        }
        IncompatibleTag::Invalid | IncompatibleTag::Variant => return None,
    })
}
