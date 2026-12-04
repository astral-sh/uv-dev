use std::collections::BTreeMap;
use std::error::Error;
use std::ops::Range;
use std::path::Path;
use std::str::FromStr;

use uv_errors::{Diagnostic, Info, SourceAnnotation, SourceFile, SourceSnippet};
use uv_fs::Simplified;
use uv_normalize::{DEV_DEPENDENCIES, GroupName};
use uv_pep508::{Requirement, VerbatimUrl, VersionOrUrl};
use uv_toml::SourcePathSegment::{Index, Key};
use uv_toml::{SourceMap, SourcePathSegment};

use crate::pyproject::PyProjectToml;

use super::{DependencyGroupError, DependencyGroupErrorInner};

/// Resolve source locations without changing the semantic dependency-group error or its sources.
pub fn diagnostic_for_error<'a>(error: &'a (dyn Error + 'static)) -> Option<Diagnostic<'a>> {
    let error = error.downcast_ref::<DependencyGroupError>().or_else(|| {
        error
            .downcast_ref::<Box<DependencyGroupError>>()
            .map(AsRef::as_ref)
    })?;
    let context = error.diagnostic.as_deref()?;
    let mut diagnostic = Diagnostic::default().with_snippet(context.primary.clone());
    for related in &context.related {
        diagnostic = diagnostic
            .with_info(Info::new(related.message.clone()).with_snippet(related.snippet.clone()));
    }
    Some(Diagnostic::context().with_source(diagnostic))
}

/// A dependency group and the group it includes during resolution.
#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct GroupInclude {
    pub(super) group: GroupName,
    pub(super) included: GroupName,
}

#[derive(Debug)]
pub(super) enum DependencyGroupProvenance {
    Includes(Vec<GroupInclude>),
    Settings(GroupName),
}

#[derive(Debug)]
pub(super) struct DependencyGroupDiagnostic {
    primary: SourceSnippet<'static>,
    related: Vec<RelatedLocation>,
}

#[derive(Debug)]
struct RelatedLocation {
    message: String,
    snippet: SourceSnippet<'static>,
}

impl DependencyGroupDiagnostic {
    pub(super) fn new(
        path: &Path,
        pyproject: &PyProjectToml,
        error: &DependencyGroupErrorInner,
        provenance: DependencyGroupProvenance,
    ) -> Option<Self> {
        let map = SourceMap::parse(pyproject.diagnostic_source()).ok()?;
        let source = SourceFile::new(
            path.join("pyproject.toml").portable_display().to_string(),
            pyproject.diagnostic_source().clone(),
        );

        match error {
            DependencyGroupErrorInner::GroupNotFound(group, parent) => {
                let DependencyGroupProvenance::Includes(includes) = provenance else {
                    return None;
                };
                let last = includes.last()?;
                if &last.group != parent || &last.included != group {
                    return None;
                }
                Self::from_includes(&source, &map, &includes, "undefined group")
            }
            DependencyGroupErrorInner::DevGroupInclude(parent) => {
                let DependencyGroupProvenance::Includes(includes) = provenance else {
                    return None;
                };
                let last = includes.last()?;
                if &last.group != parent || last.included != *DEV_DEPENDENCIES {
                    return None;
                }
                let mut diagnostic = Self::from_includes(
                    &source,
                    &map,
                    &includes,
                    "the standard `dev` group is not defined",
                )?;
                diagnostic.with_legacy_dev_location(&source, &map);
                Some(diagnostic)
            }
            DependencyGroupErrorInner::DependencyGroupCycle(cycle) => {
                let DependencyGroupProvenance::Includes(includes) = provenance else {
                    return None;
                };
                if !cycle
                    .0
                    .iter()
                    .eq(includes.iter().map(|include| &include.group))
                    || &includes.last()?.included != cycle.0.first()?
                {
                    return None;
                }
                Self::from_includes(&source, &map, &includes, "closes the cycle")
            }
            DependencyGroupErrorInner::SettingsGroupNotFound(group) => {
                let DependencyGroupProvenance::Settings(source_group) = provenance else {
                    return None;
                };
                if &source_group != group {
                    return None;
                }
                Self::from_settings(&source, &map, group)
            }
            DependencyGroupErrorInner::SettingsDevGroupInclude => {
                let DependencyGroupProvenance::Settings(group) = provenance else {
                    return None;
                };
                if group != *DEV_DEPENDENCIES {
                    return None;
                }
                let mut diagnostic = Self::from_settings(&source, &map, &group)?;
                diagnostic.with_legacy_dev_location(&source, &map);
                Some(diagnostic)
            }
            DependencyGroupErrorInner::GroupParseError(..)
            | DependencyGroupErrorInner::DependencyObjectSpecifierNotSupported(..) => None,
        }
    }

    fn from_includes(
        source: &SourceFile,
        map: &SourceMap<'_>,
        includes: &[GroupInclude],
        label: &'static str,
    ) -> Option<Self> {
        let (last, parents) = includes.split_last()?;
        let groups = GroupSource::new(map)?;
        let range = groups.include_span(last)?;
        let visible = groups.can_show(source, range.clone());
        let mut primary = SourceSnippet::new(source.clone())
            .with_annotation(SourceAnnotation::primary(range).with_label(label));
        if !visible {
            primary = primary.without_source_text();
        }
        let mut related = Vec::new();
        for include in parents.iter().rev() {
            let Some(range) = groups.include_span(include) else {
                continue;
            };
            let annotation = SourceAnnotation::secondary(range.clone())
                .with_label(format!("included by `{}`", include.group));
            if visible && groups.can_show(source, range.clone()) {
                primary = primary.with_annotation(annotation);
            } else {
                related.push(RelatedLocation {
                    message: format!(
                        "Group `{}` is included by `{}`",
                        include.included, include.group
                    ),
                    snippet: groups.restrict(
                        source,
                        range,
                        SourceSnippet::new(source.clone()).with_annotation(annotation),
                    ),
                });
            }
        }
        Some(Self { primary, related })
    }

    fn from_settings(source: &SourceFile, map: &SourceMap<'_>, group: &GroupName) -> Option<Self> {
        let parent = [Key("tool"), Key("uv"), Key("dependency-groups")];
        let key = group_keys(map, &parent).get(group).copied().flatten()?;
        let range = map.key_span(&parent, key)?;
        // Other `tool.uv` fields can share an inline table with these settings. Their values are
        // outside the dependency-group model, so only the exact location is shown.
        let primary = SourceSnippet::new(source.clone())
            .with_annotation(SourceAnnotation::primary(range).with_label("undefined group"))
            .without_source_text();
        Some(Self {
            primary,
            related: Vec::new(),
        })
    }

    fn with_legacy_dev_location(&mut self, source: &SourceFile, map: &SourceMap<'_>) {
        if let Some(range) = map.key_span(&[Key("tool"), Key("uv")], "dev-dependencies") {
            self.related.push(RelatedLocation {
                message: "Legacy development dependencies are defined here".to_string(),
                snippet: SourceSnippet::new(source.clone())
                    .with_annotation(
                        SourceAnnotation::secondary(range)
                            .with_label("legacy development dependencies"),
                    )
                    .without_source_text(),
            });
        }
    }
}

/// Index each normalized group name by its unique TOML spelling. An ambiguous
/// name cannot identify a source location.
type GroupKeys<'a> = BTreeMap<GroupName, Option<&'a str>>;

fn group_keys<'a>(map: &'a SourceMap<'_>, parent: &[SourcePathSegment<'_>]) -> GroupKeys<'a> {
    let mut keys = GroupKeys::new();
    for key in map.keys(parent).into_iter().flatten() {
        if let Ok(name) = GroupName::from_str(key) {
            keys.entry(name)
                .and_modify(|key| *key = None)
                .or_insert(Some(key));
        }
    }
    keys
}

/// Source locations and visibility of dependency group entries.
///
/// Group keys and include targets are validated names. Other entries are displayed only when the
/// decoded value is a registry requirement without arbitrary marker text.
struct GroupSource {
    includes: BTreeMap<GroupInclude, Range<usize>>,
    private: Vec<Range<usize>>,
}

impl GroupSource {
    // Index and classify entries in the document the user sees. A provisional
    // edit can insert or remove requirements in a group, shifting its indices.
    fn new(map: &SourceMap<'_>) -> Option<Self> {
        let mut includes = BTreeMap::new();
        let mut private = Vec::new();
        for key in map.keys(&[Key("dependency-groups")])? {
            let group = GroupName::from_str(key).ok()?;
            for index in 0..map.array_len(&[Key("dependency-groups"), Key(key)])? {
                let path = [Key("dependency-groups"), Key(key), Index(index)];
                if map.string(&path).is_some_and(is_registry_requirement) {
                    continue;
                }
                if map
                    .keys(&path)
                    .is_some_and(|keys| keys.eq(["include-group"]))
                {
                    let path = [
                        Key("dependency-groups"),
                        Key(key),
                        Index(index),
                        Key("include-group"),
                    ];
                    let included = GroupName::from_str(map.string(&path)?).ok()?;
                    // Resolution visits targets in declaration order. If a
                    // target fails, it stops at the first reference to it.
                    includes
                        .entry(GroupInclude {
                            group: group.clone(),
                            included,
                        })
                        .or_insert(map.span(&path)?);
                } else {
                    private.push(map.span(&path)?);
                }
            }
        }
        Some(Self { includes, private })
    }

    fn include_span(&self, include: &GroupInclude) -> Option<Range<usize>> {
        self.includes.get(include).cloned()
    }

    fn restrict(
        &self,
        source: &SourceFile,
        range: Range<usize>,
        snippet: SourceSnippet<'static>,
    ) -> SourceSnippet<'static> {
        if self.can_show(source, range) {
            snippet
        } else {
            snippet.without_source_text()
        }
    }

    fn can_show(&self, source: &SourceFile, range: Range<usize>) -> bool {
        let Some(window) = source.line_range_for_span(range) else {
            return false;
        };
        // A comment can contain arbitrary user text. Treat even a possible comment delimiter as
        // private instead of trying to redact or reinterpret it.
        if source
            .text()
            .get(window.clone())
            .is_none_or(|line| line.contains('#'))
        {
            return false;
        }
        !self
            .private
            .iter()
            .any(|private| private.start < window.end && window.start < private.end)
    }
}

fn is_registry_requirement(value: &str) -> bool {
    // Marker and comment suffixes are arbitrary user text, even when parsing discards them or
    // simplifies the marker to true.
    if value.contains(';') || value.contains('#') {
        return false;
    }
    let Ok(requirement) = Requirement::<VerbatimUrl>::from_str(value) else {
        return false;
    };
    match requirement.version_or_url {
        Some(VersionOrUrl::Url(_)) => false,
        Some(VersionOrUrl::VersionSpecifier(_)) | None => true,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::str::FromStr;

    use anyhow::{Context, Result};
    use uv_errors::SourceFile;
    use uv_normalize::GroupName;
    use uv_toml::SourceMap;

    use crate::dependency_groups::FlatDependencyGroups;
    use crate::pyproject::PyProjectToml;

    use super::{GroupInclude, GroupSource};

    #[test]
    fn include_spans_follow_normalized_keys_and_occurrences() -> Result<()> {
        let source = "# café\n[dependency-groups]\n\"Dev.Tools\" = [\"same\", { include-group = \"sAmE\" }, \"same\", { include-group = \"MISSING_Name\" }]\nsame = []\n";
        let map = SourceMap::parse(source)?;
        let pyproject =
            PyProjectToml::from_string(source.to_string(), Path::new("pyproject.toml"))?;
        let groups = GroupSource::new(&map).context("expected dependency groups")?;
        let group = GroupName::from_str("dev-tools")?;
        let ranges = [
            groups.include_span(&GroupInclude {
                group: group.clone(),
                included: GroupName::from_str("same")?,
            }),
            groups.include_span(&GroupInclude {
                group,
                included: GroupName::from_str("missing-name")?,
            }),
        ];
        let values = ranges
            .clone()
            .map(|range| range.and_then(|range| source.get(range)));
        let groups = pyproject.dependency_groups.iter().flatten().collect();
        let failure = FlatDependencyGroups::from_dependency_groups(&groups, &BTreeMap::new())
            .err()
            .context("the included group should be missing")?;
        insta::assert_debug_snapshot!((ranges, values, failure.provenance), @r#"
        (
            [
                Some(
                    69..75,
                ),
                Some(
                    105..119,
                ),
            ],
            [
                Some(
                    "\"sAmE\"",
                ),
                Some(
                    "\"MISSING_Name\"",
                ),
            ],
            Some(
                Includes(
                    [
                        GroupInclude {
                            group: GroupName(
                                "dev-tools",
                            ),
                            included: GroupName(
                                "missing-name",
                            ),
                        },
                    ],
                ),
            ),
        )
        "#);
        Ok(())
    }

    #[test]
    fn cycle_provenance_contains_only_cycle_edges() -> Result<()> {
        let pyproject = PyProjectToml::from_string(
            "[dependency-groups]\nfirst = [{ include-group = 'inner-a' }]\ninner-a = ['same', { include-group = 'inner-b' }]\ninner-b = ['same', 'same', { include-group = 'inner-a' }]\n".to_string(),
            Path::new("pyproject.toml"),
        )?;
        let groups = pyproject.dependency_groups.iter().flatten().collect();
        let failure = FlatDependencyGroups::from_dependency_groups(&groups, &BTreeMap::new())
            .err()
            .context("the dependency groups should contain a cycle")?;

        insta::assert_debug_snapshot!(failure.provenance, @r#"
        Some(
            Includes(
                [
                    GroupInclude {
                        group: GroupName(
                            "inner-a",
                        ),
                        included: GroupName(
                            "inner-b",
                        ),
                    },
                    GroupInclude {
                        group: GroupName(
                            "inner-b",
                        ),
                        included: GroupName(
                            "inner-a",
                        ),
                    },
                ],
            ),
        )
        "#);
        Ok(())
    }

    #[test]
    fn visibility_uses_decoded_requirements_and_rendered_windows() -> Result<()> {
        let source = r#"[dependency-groups]
safe = [
    "private @ https://user:password@example.com/private-1.0.0-py3-none-any.whl",
    { include-group = "missing" },
]
same-line = [{ include-group = "missing" }, "private \u0040 https\u003a//user:password@example.com/private-1.0.0-py3-none-any.whl"]
continued = [
    """private @ https://example.com/private-1.0.0-py3-none-any.whl?token=\
        sentinel-secret""", { include-group = "missing" },
]
"#
        .replace('\n', "\r\n");
        let map = SourceMap::parse(&source)?;
        let source = SourceFile::new("pyproject.toml", source.as_str());
        let groups = GroupSource::new(&map).context("expected dependency groups")?;
        let cases = ["safe", "same-line", "continued"];
        let mut visible = Vec::new();
        for group in cases {
            let range = groups
                .include_span(&GroupInclude {
                    group: GroupName::from_str(group)?,
                    included: GroupName::from_str("missing")?,
                })
                .context("the include should have a source span")?;
            visible.push(groups.can_show(&source, range));
        }
        insta::assert_debug_snapshot!(visible, @"
        [
            true,
            false,
            false,
        ]
        ");
        Ok(())
    }

    #[test]
    fn visibility_rejects_unproven_values() -> Result<()> {
        let source = r#"[dependency-groups]
registry = ["typing-extensions>=4", { include-group = "missing" }]
marker = ["safe; python_version >= '0' or python_version < '0'", { include-group = "missing" }]
comment-string = ["safe \u0023 sentinel-secret", { include-group = "missing" }]
unknown = [{ include-group = "missing" }, { private = "sentinel-secret" }]
comment = [{ include-group = "missing" }] # sentinel-secret
"#;
        let map = SourceMap::parse(source)?;
        let source = SourceFile::new("pyproject.toml", source);
        let groups = GroupSource::new(&map).context("expected dependency groups")?;
        let cases = ["registry", "marker", "comment-string", "unknown", "comment"];
        let mut visible = Vec::new();
        for group in cases {
            let range = groups
                .include_span(&GroupInclude {
                    group: GroupName::from_str(group)?,
                    included: GroupName::from_str("missing")?,
                })
                .context("the include should have a source span")?;
            visible.push(groups.can_show(&source, range));
        }
        insta::assert_debug_snapshot!(visible, @"
        [
            true,
            false,
            false,
            false,
            false,
        ]
        ");
        Ok(())
    }
}
