use std::ops::Range;
use std::str::FromStr;

use crate::MarkerReplacement;
use uv_errors::{Diagnostic, SourceAnnotation, SourceFile};
use uv_normalize::PackageName;
use uv_pep508::MarkerTree;
use uv_toml::SourcePathSegment::{Index, Key};
use uv_toml::{SourceMap, SourcePathSegment};

/// The exact source occurrence considered by marker validation.
#[derive(Debug, Clone, Copy)]
pub(super) struct SourceMarker {
    pub(super) index: usize,
    pub(super) marker: MarkerTree,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum SourcesProvenance {
    Markers {
        count: usize,
        primary: SourceMarker,
        related: SourceMarker,
    },
    Empty,
}

/// Source locations retained for a `tool.uv.sources` validation error.
#[derive(Debug)]
pub struct SourcesDiagnostic {
    package: PackageName,
    source: SourceFile,
    scope: uv_toml::DeclarationScope,
    primary: Range<usize>,
    related: Option<Range<usize>>,
}

impl SourcesDiagnostic {
    pub(super) fn new(
        source: &SourceFile,
        package: &PackageName,
        provenance: SourcesProvenance,
    ) -> Option<Self> {
        let map = SourceMap::parse(source.text()).ok()?;
        let parent = [Key("tool"), Key("uv"), Key("sources")];
        let mut keys = map
            .keys(&parent)?
            .filter(|key| PackageName::from_str(key).is_ok_and(|candidate| &candidate == package));
        let key = keys.next()?;
        if keys.next().is_some() {
            return None;
        }
        let path = [Key("tool"), Key("uv"), Key("sources"), Key(key)];

        match provenance {
            SourcesProvenance::Markers {
                count,
                primary,
                related,
            } => {
                if map.array_len(&path)? != count || primary.marker.is_disjoint(related.marker) {
                    return None;
                }
                let primary = marker_span(&map, &path, primary)?;
                let related = marker_span(&map, &path, related)?;
                Some(Self {
                    package: package.clone(),
                    source: source.clone(),
                    scope: map.declaration_scope(&path),
                    primary,
                    related: Some(related),
                })
            }
            SourcesProvenance::Empty => {
                if map.array_len(&path)? != 0 {
                    return None;
                }
                Some(Self {
                    package: package.clone(),
                    source: source.clone(),
                    scope: map.declaration_scope(&path),
                    primary: map.span(&path)?,
                    related: None,
                })
            }
        }
    }

    pub(super) fn locate(&self, replacement: &mut MarkerReplacement) {
        replacement.locate(&self.source, self.primary.clone());
    }

    pub(super) fn diagnostic(&self, error: &super::SourceError) -> Diagnostic<'_> {
        let Some(related) = &self.related else {
            return Diagnostic::new(format!("No sources were specified for `{}`", self.package))
                .with_snippet(
                    self.scope
                        .snippet(&self.source, &self.primary)
                        .with_annotation(SourceAnnotation::primary(self.primary.clone())),
                );
        };
        let (summary, primary, secondary) = if matches!(error, super::SourceError::MissingMarkers) {
            (
                format!(
                    "Each source for `{}` needs a marker (e.g., `marker = \"sys_platform == 'linux'\"`)",
                    self.package
                ),
                "missing marker",
                "other source",
            )
        } else {
            (
                format!("Overlapping source markers for `{}`", self.package),
                "overlapping marker",
                "conflicts with this marker",
            )
        };
        self.scope.conflict(
            &self.source,
            (&self.primary, primary),
            (related, secondary),
            summary,
        )
    }
}

fn marker_span(
    map: &SourceMap<'_>,
    parent: &[SourcePathSegment<'_>],
    occurrence: SourceMarker,
) -> Option<Range<usize>> {
    let mut path = parent.to_vec();
    path.push(Index(occurrence.index));
    let declaration = map.span(&path)?;
    path.push(Key("marker"));
    if let Some(marker) = map.string(&path) {
        if MarkerTree::from_str(marker).ok()? != occurrence.marker {
            return None;
        }
        map.span(&path)
    } else if map.span(&path).is_none() && occurrence.marker.is_true() {
        Some(declaration)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::str::FromStr;

    use insta::assert_snapshot;
    use uv_errors::{
        ErrorOptions, Hinted, Hints, SourceFile, SuggestionApplicability,
        write_error_chain_with_options,
    };
    use uv_normalize::PackageName;
    use uv_pep508::MarkerTree;
    use uv_toml::SourceMap;
    use uv_toml::SourcePathSegment::{Index, Key};

    use crate::pyproject::{PyProjectToml, SourceError, diagnostic_for_error};

    use super::{SourceMarker, SourcesDiagnostic, SourcesProvenance};

    fn format_error(source: &str) -> String {
        let error = PyProjectToml::from_string(source.to_string(), "pyproject.toml")
            .expect_err("invalid source declarations");
        assert!(
            error
                .source()
                .expect("source validation error")
                .is::<SourceError>()
        );
        let mut output = String::new();
        write_error_chain_with_options(
            &error,
            &Hints::none(),
            ErrorOptions::default()
                .with_stream(&mut output)
                .with_width_override(usize::MAX)
                .with_diagnostic(|error| {
                    diagnostic_for_error(error).or_else(|| {
                        error
                            .downcast_ref::<SourceError>()
                            .map(|error| uv_errors::Diagnostic::default().with_hints(error.hints()))
                    })
                }),
        )
        .expect("format source diagnostic");
        anstream::adapter::strip_str(&output).to_string()
    }

    #[test]
    fn overlapping_source_occurrences() {
        let source = "# café\r\n[tool.uv.sources]\r\n\"My.Package\" = [\r\n  { index = 'private', marker = \"sys_platform == 'linux'\", extra = 'other' },\r\n  { url = 'https://example.com/one.whl', marker = \"sys_platform == 'linux'\" },\r\n  { url = 'https://example.com/two.whl', marker = \"python_version >= '3.12'\" },\r\n]\r\n";
        assert_snapshot!(format_error(source), @r#"
        error: Overlapping source markers for `my-package`
           --> pyproject.toml:6:51
            |
          5 |   { url = 'https://example.com/one.whl', marker = "sys_platform == 'linux'" },
            |                                                   ------------------------- conflicts with this marker
          6 |   { url = 'https://example.com/two.whl', marker = "python_version >= '3.12'" },
            |                                                   ^^^^^^^^^^^^^^^^^^^^^^^^^^ overlapping marker

        hint: restrict this marker to `python_full_version >= '3.12' and sys_platform != 'linux'`
           --> pyproject.toml:6:51
        "#);
    }

    #[test]
    fn missing_source_marker_in_array_tables() {
        let source = "[[tool.uv.sources.demo]]\nindex = 'first'\nmarker = \"sys_platform == 'linux'\"\n[[tool.uv.sources.demo]]\nurl = 'https://example.com/demo.whl'\n";
        assert_snapshot!(format_error(source), @r#"
        error: Each source for `demo` needs a marker (e.g., `marker = "sys_platform == 'linux'"`)
           --> pyproject.toml:4:1
            |
          3 | marker = "sys_platform == 'linux'"
            |          ------------------------- other source
          4 | [[tool.uv.sources.demo]]
            | ^^^^^^^^^^^^^^^^^^^^^^^^ missing marker
        "#);
    }

    #[test]
    fn empty_source_array() {
        assert_snapshot!(format_error("tool.uv.sources.demo = []\n"), @"
        error: No sources were specified for `demo`
           --> pyproject.toml:1:24
            |
          1 | tool.uv.sources.demo = []
            |                        ^^
        ");
    }

    #[test]
    fn mismatched_source_occurrence_has_no_location() {
        let marker = MarkerTree::from_str("sys_platform == 'linux'").expect("valid marker");
        let source = "[tool.uv.sources]\ndemo = [{ index = 'first', marker = \"sys_platform == 'linux'\" }, { index = 'second', marker = \"sys_platform == 'win32'\" }]\n";
        let diagnostic = SourcesDiagnostic::new(
            &SourceFile::new("pyproject.toml", source),
            &PackageName::from_str("demo").expect("valid package name"),
            SourcesProvenance::Markers {
                count: 2,
                primary: SourceMarker { index: 1, marker },
                related: SourceMarker { index: 0, marker },
            },
        );
        assert!(diagnostic.is_none());
    }

    #[test]
    fn non_adjacent_source_markers_conflict() {
        let source = "[tool.uv.sources]\ndemo = [\n  { index = 'first', marker = \"sys_platform == 'linux'\" },\n  { index = 'middle', marker = \"sys_platform == 'win32'\" },\n  { index = 'last', marker = \"sys_platform == 'linux'\" },\n]\n";
        let error = PyProjectToml::from_string(source.to_string(), "pyproject.toml")
            .expect_err("non-adjacent source markers overlap");
        assert!(matches!(
            error
                .source()
                .and_then(|error| error.downcast_ref::<SourceError>()),
            Some(SourceError::OverlappingMarkers { .. })
        ));
        assert_snapshot!(format_error(source), @r#"
        error: Overlapping source markers for `demo`
           --> pyproject.toml:5:30
            |
          5 |   { index = 'last', marker = "sys_platform == 'linux'" },
            |                              ^^^^^^^^^^^^^^^^^^^^^^^^^ overlapping marker
            |
           ::: pyproject.toml:3:31
            |
          3 |   { index = 'first', marker = "sys_platform == 'linux'" },
            |                               ------------------------- conflicts with this marker

        hint: make the source markers disjoint, or remove one of the overlapping sources
        "#);
    }

    #[test]
    fn non_adjacent_source_marker_is_missing() {
        let source = "[tool.uv.sources]\ndemo = [\n  { index = 'first' },\n  { index = 'middle', marker = \"sys_platform == 'linux'\", extra = 'other' },\n  { index = 'last', marker = \"sys_platform == 'linux'\" },\n]\n";
        let error = PyProjectToml::from_string(source.to_string(), "pyproject.toml")
            .expect_err("a non-adjacent source is missing its marker");
        assert!(matches!(
            error
                .source()
                .and_then(|error| error.downcast_ref::<SourceError>()),
            Some(SourceError::MissingMarkers)
        ));
        assert_snapshot!(format_error(source), @r#"
        error: Each source for `demo` needs a marker (e.g., `marker = "sys_platform == 'linux'"`)
           --> pyproject.toml:3:3
            |
          3 |   { index = 'first' },
            |   ^^^^^^^^^^^^^^^^^^^ missing marker
            |
           ::: pyproject.toml:5:30
            |
          5 |   { index = 'last', marker = "sys_platform == 'linux'" },
            |                              ------------------------- other source
        "#);
    }

    #[test]
    fn overlapping_source_markers_in_distinct_scopes() {
        let source = "[tool.uv.sources]\ndemo = [\n  { index = 'first', marker = \"sys_platform == 'linux'\", extra = 'one' },\n  { index = 'middle', marker = \"sys_platform == 'linux'\", group = 'dev' },\n  { index = 'last', marker = \"sys_platform == 'linux'\", extra = 'two' },\n]\n";
        PyProjectToml::from_string(source.to_string(), "pyproject.toml")
            .expect("different source scopes may overlap");
    }

    #[test]
    fn marker_suggestion_targets_the_validated_toml_occurrence() {
        let source = "# café\r\n[tool.uv.sources]\r\n\"My.Package\" = [\r\n  { index = 'other', marker = \"sys_platform == 'linux'\", extra = 'other' },\r\n  { url = 'https://example.com/one.whl', marker = \"sys_platform == 'linux'\" },\r\n  { url = 'https://example.com/two.whl', marker = \"python_version >= \\u00273.12\\u0027\" },\r\n  { url = 'https://example.com/three.whl', marker = \"sys_platform == 'darwin'\" },\r\n]\r\n";
        let error = PyProjectToml::from_string(source.to_string(), "pyproject.toml")
            .expect_err("source markers overlap");
        let Some(SourceError::OverlappingMarkers {
            replacement: Some(replacement),
            ..
        }) = error.source().and_then(|error| error.downcast_ref())
        else {
            panic!("the actual source error should own the exact suggestion");
        };
        let suggestion = replacement
            .suggestion
            .as_ref()
            .expect("located marker edit");
        assert_eq!(
            suggestion.applicability(),
            SuggestionApplicability::DisplayOnly
        );
        let [edit] = suggestion.edits() else {
            panic!("one marker value should be replaced");
        };
        let path = [
            Key("tool"),
            Key("uv"),
            Key("sources"),
            Key("My.Package"),
            Index(2),
            Key("marker"),
        ];
        let original = SourceMap::parse(source).expect("valid TOML");
        assert_eq!(Some(edit.range()), original.span(&path));

        let mut updated = suggestion.source().text().to_string();
        updated.replace_range(edit.range(), edit.replacement());
        PyProjectToml::from_string(updated, "pyproject.toml")
            .expect("the selected source markers are now disjoint");
    }

    #[test]
    fn a_fully_covered_marker_does_not_suggest_an_impossible_replacement() {
        let source = "[tool.uv.sources]\ndemo = [{ index = 'one', marker = \"sys_platform == 'linux'\" }, { index = 'two', marker = \"sys_platform == 'linux'\" }]\n";
        let error = PyProjectToml::from_string(source.to_string(), "pyproject.toml")
            .expect_err("the markers are identical");
        let Some(SourceError::OverlappingMarkers { replacement, .. }) =
            error.source().and_then(|error| error.downcast_ref())
        else {
            panic!("expected a marker conflict");
        };
        assert!(replacement.is_none());
        assert!(!format_error(source).contains("python_version < '0'"));
    }
}
