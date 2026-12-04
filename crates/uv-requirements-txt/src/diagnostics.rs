use std::error::Error;
use std::ops::Range;
use std::sync::Arc;

use uv_configuration::RequirementsInput;
use uv_distribution_types::RequirementProvenance;
use uv_errors::{Diagnostic, SourceAnnotation, SourceFile, SourceSnippet};
use uv_fs::Simplified;
use uv_pep508::{Pep508Error, Pep508ErrorSource, redact_expanded_url};
use uv_pypi_types::VerbatimParsedUrl;

use crate::{
    DeclaredIndex, IndexLocation, MakeEditableError, RequirementsTxtFileError,
    RequirementsTxtParserError,
};

/// Incompatible default indexes in one file, its includes, or separate inputs.
#[derive(Debug, thiserror::Error)]
#[error("Multiple `--index-url` values provided")]
pub struct IndexConflict {
    first: Arc<IndexLocation>,
    second: Arc<IndexLocation>,
}

impl IndexConflict {
    /// Describe the effective declaration and the index that conflicts with it.
    pub fn new(first: &DeclaredIndex, second: &DeclaredIndex) -> Self {
        Self {
            first: first.location.clone(),
            second: second.location.clone(),
        }
    }

    fn diagnostic(&self) -> Diagnostic<'_> {
        let mut primary = self.second.source.clone();
        if let Some(range) = &self.second.range {
            primary = primary.with_annotation(
                SourceAnnotation::primary(range.clone()).with_label("conflicting index"),
            );
        }
        let mut previous = self.first.source.clone();
        if let Some(range) = &self.first.range {
            previous = previous.with_annotation(
                SourceAnnotation::secondary(range.clone()).with_label("previous declaration"),
            );
        }
        Diagnostic::new(self.to_string())
            .with_snippet(primary)
            .with_snippet(previous)
    }
}

/// Resolve user-facing source locations for a requirements-file error in a source chain.
pub fn diagnostic_for_error<'a>(error: &'a (dyn Error + 'static)) -> Option<Diagnostic<'a>> {
    if let Some(conflict) = error.downcast_ref::<IndexConflict>() {
        return Some(conflict.diagnostic());
    }
    error
        .downcast_ref::<RequirementsTxtFileError>()
        .or_else(|| {
            error
                .downcast_ref::<Box<RequirementsTxtFileError>>()
                .map(AsRef::as_ref)
        })?
        .diagnostic()
}

/// Retain the decoded text used by the parser, rather than reading the file again during rendering.
pub(super) fn source_file(input: &RequirementsInput, text: impl Into<Arc<str>>) -> SourceFile {
    let name = match input {
        RequirementsInput::Stdin => "<stdin>".to_string(),
        RequirementsInput::Local(path) => path.portable_display().to_string(),
        RequirementsInput::Remote(url) => url.to_report_url().to_string(),
    };
    let text = text.into();
    // The parser accepts bare CR as well as CRLF. Use LF for each bare CR so
    // the renderer counts the same lines while byte offsets remain valid.
    if text
        .match_indices('\r')
        .any(|(index, _)| text.as_bytes().get(index + 1) != Some(&b'\n'))
    {
        let mut chars = text.chars().peekable();
        let mut normalized = String::with_capacity(text.len());
        while let Some(c) = chars.next() {
            normalized.push(if c == '\r' && chars.peek() != Some(&'\n') {
                '\n'
            } else {
                c
            });
        }
        return SourceFile::new(name, normalized);
    }
    SourceFile::new(name, text)
}

pub(super) fn requirement_provenance(
    source_file: &SourceFile,
    range: Range<usize>,
) -> RequirementProvenance {
    let show_source = source_file
        .lines_for_span(range.clone())
        .is_some_and(|lines| !lines.contains(['@', ':', '/', '#', '$', '\\']));
    let provenance = RequirementProvenance::new(source_file.clone(), range);
    if show_source {
        provenance.with_source_text()
    } else {
        provenance
    }
}

impl RequirementsTxtFileError {
    fn diagnostic(&self) -> Option<Diagnostic<'_>> {
        let source_file = self.source_file.as_ref()?;

        let diagnostic = match self.error.as_ref() {
            RequirementsTxtParserError::NonEditable {
                source: MakeEditableError::Registry,
                start,
                end,
                ..
            } => Diagnostic::new("Unsupported editable requirement").with_snippet(snippet(
                source_file,
                *start..*end,
                "not editable",
            )),
            RequirementsTxtParserError::NoBinary { start, end, .. } => Diagnostic::new(
                "Invalid specifier for `--no-binary`",
            )
            .with_snippet(snippet(source_file, *start..*end, "invalid package name")),
            RequirementsTxtParserError::OnlyBinary { start, end, .. } => Diagnostic::new(
                "Invalid specifier for `--only-binary`",
            )
            .with_snippet(snippet(source_file, *start..*end, "invalid package name")),
            RequirementsTxtParserError::MultipleIndexes(conflict) => conflict.diagnostic(),
            RequirementsTxtParserError::UnnamedRequirement { start, end, .. } => Diagnostic::new(
                self.error.to_string(),
            )
            .with_snippet(snippet(source_file, *start..*end, "missing package name")),
            RequirementsTxtParserError::EditableConstraint { start, end } => Diagnostic::new(
                self.error.to_string(),
            )
            .with_snippet(snippet(source_file, *start..*end, "editable requirement")),
            RequirementsTxtParserError::Parser {
                message,
                line,
                column,
            } => Diagnostic::new(message.as_str()).with_snippet(snippet(
                source_file,
                point_span(source_file.text(), *line, *column)?,
                "invalid requirements syntax",
            )),
            RequirementsTxtParserError::UnsupportedRequirement { source, start, end } => {
                Diagnostic::context().with_source(pep508_diagnostic(
                    source_file,
                    source,
                    *start..*end,
                    "unsupported requirement",
                )?)
            }
            RequirementsTxtParserError::Pep508 { source, start, end } => Diagnostic::context()
                .with_source(pep508_diagnostic(
                    source_file,
                    source,
                    *start..*end,
                    "invalid requirement",
                )?),
            RequirementsTxtParserError::ParsedUrl { source, start, end } => Diagnostic::context()
                .with_source(pep508_diagnostic(
                    source_file,
                    source,
                    *start..*end,
                    "invalid URL",
                )?),
            RequirementsTxtParserError::Subfile { source, start, end } => {
                let mut site = secondary_snippet(source_file, *start..*end, "included here");
                // Remote includes accept URL spellings that the parser normalizes. Their
                // typed source name is safe to display, but their original text may contain secrets.
                if matches!(source.file.as_ref(), RequirementsInput::Remote(_)) {
                    site = site.without_source_text();
                }
                Diagnostic::context().with_snippet(site)
            }
            // These variants already use typed URL presentation to redact credentials. A raw
            // source excerpt must not turn a redacted URL back into its original spelling.
            RequirementsTxtParserError::Url { .. }
            | RequirementsTxtParserError::FileUrl { .. }
            | RequirementsTxtParserError::RequirementsInput { .. }
            | RequirementsTxtParserError::VerbatimUrl { .. }
            | RequirementsTxtParserError::NonEditable {
                source: MakeEditableError::Url(_),
                ..
            }
            | RequirementsTxtParserError::Io(_)
            | RequirementsTxtParserError::UrlConversion(_)
            | RequirementsTxtParserError::UnsupportedUrl(_)
            | RequirementsTxtParserError::MissingRequirementPrefix(_) => return None,
            #[cfg(feature = "http")]
            RequirementsTxtParserError::Reqwest(..)
            | RequirementsTxtParserError::ClientBuild(..) => return None,
        };
        Some(diagnostic)
    }
}

pub(super) fn index_snippet(
    source_file: &SourceFile,
    range: &Range<usize>,
    unquoted: &str,
) -> SourceSnippet<'static> {
    // Unquoting can join a split variable reference. Expansion can then supply a
    // URL delimiter ahead of a literal credential.
    if unquoted.contains("${")
        || source_file
            .lines_for_span(range.clone())
            .is_some_and(|line| line.contains("${"))
    {
        return SourceSnippet::new(source_file.clone()).without_source_text();
    }
    source_snippet(source_file, range)
}

fn source_snippet(source_file: &SourceFile, range: &Range<usize>) -> SourceSnippet<'static> {
    let snippet = SourceSnippet::new(source_file.clone());
    let Some(excerpt) = source_file.lines_for_span(range.clone()) else {
        return snippet.without_source_text();
    };
    // The URL parser accepts abbreviated schemes and strips tabs. Check the entire
    // excerpt before showing it, including comments and text beyond the error span.
    let private = match excerpt.split_once("://") {
        Some((prefix, rest)) => {
            prefix.contains(':')
                || prefix
                    .split_whitespace()
                    .any(|word| word.contains('@') && word != "@")
                || rest.contains(['@', ':', '?', '#', '\\', '\t'])
        }
        None => excerpt.contains(['@', ':']),
    };
    if private || (excerpt.contains("${") && redact_expanded_url(excerpt) != excerpt) {
        snippet.without_source_text()
    } else {
        snippet
    }
}

fn snippet(
    source_file: &SourceFile,
    range: Range<usize>,
    label: &'static str,
) -> SourceSnippet<'static> {
    source_snippet(source_file, &range)
        .with_annotation(SourceAnnotation::primary(range).with_label(label))
}

fn secondary_snippet(
    source_file: &SourceFile,
    range: Range<usize>,
    label: &'static str,
) -> SourceSnippet<'static> {
    source_snippet(source_file, &range)
        .with_annotation(SourceAnnotation::secondary(range).with_label(label))
}

/// Override only the presentation of the PEP 508 source. Its own `Display` includes an underline
/// relative to the requirement substring, which would duplicate the actual file location.
fn pep508_diagnostic(
    source_file: &SourceFile,
    error: &Pep508Error<VerbatimParsedUrl>,
    statement: Range<usize>,
    label: &'static str,
) -> Option<Diagnostic<'static>> {
    if matches!(&error.message, Pep508ErrorSource::UrlError(_)) {
        return None;
    }
    let site = if let Some(range) = mapped_pep508_span(source_file.text(), error, statement.clone())
    {
        snippet(source_file, range, label)
    } else {
        // The parser can remove sensitive components from its input before producing an
        // error. Only use the physical location when the retained inputs disagree.
        snippet(source_file, statement, label).without_source_text()
    };
    Some(Diagnostic::new(error.diagnostic_message()).with_snippet(site))
}

/// A leaf span is relative to the exact input passed to PEP 508 parsing. A transformed input has
/// no direct mapping, so the caller falls back to the containing requirements-file statement.
fn mapped_pep508_span(
    text: &str,
    error: &Pep508Error<VerbatimParsedUrl>,
    statement: Range<usize>,
) -> Option<Range<usize>> {
    let input = text.get(statement.clone())?;
    if input != error.input {
        return None;
    }

    let start = statement.start.checked_add(error.start)?;
    let end = if error.start == input.len() && error.len <= 1 {
        // The PEP 508 parser allows a one-character underline just beyond its input.
        start
    } else {
        start.checked_add(error.len)?
    };
    if start > statement.end || end > statement.end || text.get(start..end).is_none() {
        return None;
    }
    Some(start..end)
}

/// Translate the parser's one-based Unicode-codepoint coordinates back into decoded UTF-8 bytes.
fn point_span(text: &str, line: usize, column: usize) -> Option<Range<usize>> {
    let mut current_line = 1;
    let mut current_column = 1;
    let mut characters = text.char_indices().peekable();
    while let Some((offset, character)) = characters.next() {
        if (current_line, current_column) == (line, column) {
            let end = match character {
                '\r' | '\n' => offset,
                character => offset + character.len_utf8(),
            };
            return Some(offset..end);
        }
        match character {
            '\r' => {
                if characters.peek().is_some_and(|(_, next)| *next == '\n') {
                    characters.next();
                }
                current_line += 1;
                current_column = 1;
            }
            '\n' => {
                current_line += 1;
                current_column = 1;
            }
            _ => current_column += 1,
        }
    }
    ((current_line, current_column) == (line, column)).then_some(text.len()..text.len())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::{Context, Result};
    use uv_pep508::{Pep508Error, Pep508ErrorSource};

    use crate::RequirementsTxtRequirement;

    use super::{mapped_pep508_span, point_span};

    #[test]
    fn pep508_span_uses_original_decoded_bytes() -> Result<()> {
        let requirement = "flask==1.0.x";
        let prefix = "# café\r\n";
        let text = format!("{prefix}{requirement} \\\r\n    --hash=sha256:abc\r\n");
        let error = RequirementsTxtRequirement::parse(requirement, Path::new("."), false)
            .err()
            .context("the requirement should be invalid")?;
        let span = prefix.len()..prefix.len() + requirement.len();

        insta::assert_debug_snapshot!(mapped_pep508_span(&text, &error, span), @"
        Some(
            14..21,
        )
        ");
        Ok(())
    }

    #[test]
    fn pep508_span_rejects_unmapped_or_invalid_input() {
        let error = |input: &str, start, len| Pep508Error {
            message: Pep508ErrorSource::String("invalid requirement".to_string()),
            input: input.to_string(),
            start,
            len,
        };
        let text = "# café\nflask";
        let start = "# café\n".len();
        let span = start..text.len();

        insta::assert_debug_snapshot!((
            mapped_pep508_span(text, &error("different input", 0, 1), span.clone()),
            mapped_pep508_span(text, &error("flask", usize::MAX, 1), span.clone()),
            mapped_pep508_span(text, &error("flask", 1, usize::MAX), span.clone()),
            mapped_pep508_span(text, &error("flask", 5, 1), span),
            mapped_pep508_span("é", &error("é", 1, 1), 0..2),
        ), @"
        (
            None,
            None,
            None,
            Some(
                13..13,
            ),
            None,
        )
        ");
    }

    #[test]
    fn point_span_uses_unicode_codepoints_and_crlf() {
        let text = "é\r\nflask\r\n";
        insta::assert_debug_snapshot!((
            point_span(text, 1, 1),
            point_span(text, 1, 2),
            point_span(text, 2, 1),
            point_span(text, 3, 1),
            point_span(text, 4, 1),
        ), @"
        (
            Some(
                0..2,
            ),
            Some(
                2..2,
            ),
            Some(
                4..5,
            ),
            Some(
                11..11,
            ),
            None,
        )
        ");
    }
}
