use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::ops::Range;

use uv_errors::{Diagnostic, SourceAnnotation, SourceFile, SourceSnippet};
use uv_redacted::{SafeUrl, redact_source_urls};

/// The source value containing the fields described by a semantic diagnostic.
#[derive(Debug)]
pub struct DeclarationScope(pub(crate) Option<Range<usize>>);

impl DeclarationScope {
    /// Limit a zero-context excerpt to the declaration, including its enclosing key syntax.
    pub fn snippet(&self, source: &SourceFile, range: &Range<usize>) -> SourceSnippet<'static> {
        let snippet = SourceSnippet::new(source.clone());
        if self.can_show(source, range) {
            snippet
        } else {
            snippet.without_source_text()
        }
    }

    /// Display two conflicting declarations together, sharing an excerpt when possible.
    pub fn conflict(
        &self,
        source: &SourceFile,
        primary: (&Range<usize>, &'static str),
        related: (&Range<usize>, &'static str),
        summary: String,
    ) -> Diagnostic<'static> {
        let here = SourceAnnotation::primary(primary.0.clone()).with_label(primary.1);
        let other = SourceAnnotation::secondary(related.0.clone()).with_label(related.1);
        if self.can_show(source, primary.0) && self.can_show(source, related.0) {
            Diagnostic::new(summary).with_snippet(
                SourceSnippet::new(source.clone())
                    .with_annotation(here)
                    .with_annotation(other),
            )
        } else {
            Diagnostic::new(summary)
                .with_snippet(self.snippet(source, primary.0).with_annotation(here))
                .with_snippet(self.snippet(source, related.0).with_annotation(other))
        }
    }

    /// Whether the complete displayed lines belong to this declaration and are safe to render.
    pub fn can_show(&self, source: &SourceFile, range: &Range<usize>) -> bool {
        // A table or array of tables has separate assignments. Use the annotated field
        // itself when the enclosing declaration has no single value span.
        let declaration = self.0.as_ref().unwrap_or(range);
        source
            .line_range_for_span(range.clone())
            .filter(|line| {
                let text = source.text();
                text.get(line.start..declaration.start.max(line.start))
                    .is_some_and(is_assignment_prefix)
                    && text
                        .get(declaration.end.min(line.end)..line.end)
                        .is_some_and(|suffix| {
                            suffix.bytes().all(|byte| {
                                byte.is_ascii_whitespace() || matches!(byte, b'}' | b',')
                            })
                        })
            })
            .and_then(|line| source.text().get(line))
            .is_some_and(|lines| {
                // A comment within an array or inline table can contain arbitrary data.
                !toml_parser::Source::new(lines)
                    .lex()
                    .any(|token| token.kind() == toml_parser::lexer::TokenKind::Comment)
                    && !lines.contains('\\')
                    && !lines.contains("\"\"\"")
                    && !lines.contains("'''")
                    && lines.split(['"', '\'']).all(|part| {
                        // Let the renderer mask credentials only in a literal, canonical URL.
                        !part.contains(['@', '?'])
                            || (part.contains("://")
                                && SafeUrl::parse(part).is_ok_and(|url| url.as_str() == part))
                    })
            })
    }
}

/// The value is located by its semantic path in a valid document. Each enclosing inline table
/// contributes a key followed by an equals sign. A sibling value requires a comma within that
/// prefix and cannot parse as part of a key.
fn is_assignment_prefix(prefix: &str) -> bool {
    prefix.split('{').all(|part| {
        let part = part.trim();
        part.is_empty()
            || part
                .strip_suffix('=')
                .is_some_and(|key| toml_edit::Key::parse(key.trim()).is_ok())
    })
}

/// A transparently displayed parser error with optional retained input.
///
/// The original error is not rewritten, and its source chain is unchanged. Callers that already
/// expose the original error as a source can instead retain a [`SourceFile`] beside that source.
pub struct ParseError<E> {
    error: Box<E>,
    document: Option<SourceFile>,
    mapped: Option<Box<MappedMessage>>,
}

#[derive(Debug)]
struct MappedMessage {
    offset: usize,
    span: Range<usize>,
    message: Box<str>,
}

impl<E> ParseError<E> {
    /// Retain the exact decoded document passed to the parser.
    pub fn new(error: E, document: SourceFile) -> Self {
        Self {
            error: Box::new(error),
            document: Some(document),
            mapped: None,
        }
    }

    /// Retain the masked parser message and its span in a source snapshot.
    /// The snapshot starts at byte `offset` of the original file.
    pub fn new_with_span(
        error: E,
        document: SourceFile,
        offset: usize,
        span: Range<usize>,
        message: Box<str>,
    ) -> Self {
        Self {
            error: Box::new(error),
            document: Some(document),
            mapped: Some(Box::new(MappedMessage {
                offset,
                span,
                message,
            })),
        }
    }

    /// Render a mapped error using the message masked against its parser input.
    pub fn diagnostic<'a>(
        &'a self,
        message: &'a str,
        span: Option<Range<usize>>,
    ) -> Option<Diagnostic<'a>> {
        let document = self.document()?;
        if let Some(mapped) = &self.mapped {
            let snippet = SourceSnippet::from_span(document.clone(), mapped.span.clone())?;
            Some(Diagnostic::new(mapped.message.as_ref()).with_snippet(snippet))
        } else {
            diagnostic_for_span(message, span, document)
        }
    }

    /// The mapped byte range in the original file, when the parser read extracted content.
    pub fn mapped_span(&self) -> Option<Range<usize>> {
        let mapped = self.mapped.as_ref()?;
        let start = mapped.offset.checked_add(mapped.span.start)?;
        let end = mapped.offset.checked_add(mapped.span.end)?;
        Some(start..end)
    }

    /// The original parser error.
    pub fn original(&self) -> &E {
        &self.error
    }

    /// The source snapshot retained by the parse boundary, if available.
    pub fn document(&self) -> Option<&SourceFile> {
        self.document.as_ref()
    }
}

impl<E> From<E> for ParseError<E> {
    fn from(error: E) -> Self {
        Self {
            error: Box::new(error),
            document: None,
            mapped: None,
        }
    }
}

impl<E> fmt::Debug for ParseError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The parser may retain the complete input in its error.
        formatter
            .debug_struct("ParseError")
            .field("parser", &std::any::type_name::<E>())
            .field("document", &self.document)
            .finish_non_exhaustive()
    }
}

impl<E: fmt::Display> fmt::Display for ParseError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(formatter)
    }
}

impl<E: Error + 'static> Error for ParseError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.error.source()
    }
}

/// Describe a TOML parser message using its typed span and retained input.
///
/// An unavailable or invalid span leaves the original parser display in use, including any
/// deserialization key path. Only the first physical line touched by the span is displayed.
pub fn diagnostic_for_span<'a>(
    message: &'a str,
    span: Option<Range<usize>>,
    document: &SourceFile,
) -> Option<Diagnostic<'a>> {
    let snippet = SourceSnippet::from_span(document.clone(), span?)?;
    Some(Diagnostic::new(redact_message(message, document.text())).with_snippet(snippet))
}

/// Mask a parser message that can repeat decoded strings from the TOML input.
pub fn redact_message<'a>(message: &'a str, input: &str) -> Cow<'a, str> {
    // Serde and custom deserializers can interpolate a value verbatim. Its
    // delimiters can occur in the value itself, and the error span can point to
    // an enclosing table. Recover the exact strings from the parser input.
    if !message.contains(':') {
        return redact_source_urls(message);
    }
    let Cow::Owned(masked) = redact_source_urls(input) else {
        return redact_source_urls(message);
    };
    let source = toml_parser::Source::new(input);
    let masked = toml_parser::Source::new(&masked);
    let mut replacements = Vec::new();
    for token in source
        .lex()
        .filter(|token| token.kind().encoding().is_some())
    {
        // Masking preserves byte offsets, so the token identifies both spellings.
        let (Some(raw), Some(safe)) = (source.get(token), masked.get(token)) else {
            continue;
        };
        if raw.as_str() == safe.as_str() {
            continue;
        }
        let mut original: Cow<'_, str> = Cow::Borrowed("");
        let _ = raw.decode_scalar(&mut original, &mut ());
        if !original.is_empty() && message.contains(original.as_ref()) {
            let mut replacement = String::new();
            let _ = safe.decode_scalar(&mut replacement, &mut ());
            replacements.push((original, replacement));
        }
    }
    if replacements.is_empty() {
        return redact_source_urls(message);
    }
    replacements.sort_unstable_by_key(|(value, _)| std::cmp::Reverse(value.len()));
    let mut safe = message.to_owned();
    for (value, masked) in replacements {
        safe = safe.replace(value.as_ref(), &masked);
    }
    Cow::Owned(redact_source_urls(&safe).into_owned())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use insta::assert_snapshot;
    use serde::Deserialize;
    use uv_errors::SourceFile;

    use super::{ParseError, diagnostic_for_span};

    #[test]
    fn retains_the_original_parser_error() {
        #[derive(Deserialize)]
        struct Settings {
            #[serde(rename = "count")]
            _count: usize,
        }

        let input = "count = 'invalid'";
        let original = toml::from_str::<Settings>(input)
            .err()
            .expect("invalid integer in test input");
        let error = ParseError::new(original, SourceFile::new("uv.toml", input));
        assert!(!format!("{error:?}").contains(input));
        assert!(error.source().is_none());
        assert!(
            diagnostic_for_span(
                error.original().message(),
                error.original().span(),
                error.document().expect("retained input"),
            )
            .is_some()
        );
        assert_snapshot!(error, @r#"
        TOML parse error at line 1, column 9
          |
        1 | count = 'invalid'
          |         ^^^^^^^^^
        invalid type: string "invalid", expected usize
        "#);
    }

    #[test]
    fn spanless_deserialization_retains_the_key_path() {
        #[derive(Deserialize)]
        struct Settings {
            #[serde(rename = "outer")]
            _outer: Nested,
        }

        #[derive(Deserialize)]
        struct Nested {
            #[serde(rename = "count")]
            _count: usize,
        }

        let input = "[outer]\ncount = 'invalid'";
        let value = toml::from_str::<toml::Value>(input).expect("valid TOML in test input");
        let original = value
            .try_into::<Settings>()
            .err()
            .expect("invalid integer in test input");
        assert!(original.span().is_none());
        let error = ParseError::new(original, SourceFile::new("uv.toml", input));
        assert!(
            diagnostic_for_span(
                error.original().message(),
                error.original().span(),
                error.document().expect("retained input"),
            )
            .is_none()
        );
        assert_snapshot!(error, @r#"
        invalid type: string "invalid", expected usize
        in `outer.count`
        "#);
    }
    #[test]
    fn declaration_line_visibility() -> Result<(), toml_edit::TomlError> {
        use crate::{
            SourceMap,
            SourcePathSegment::{Index, Key},
        };

        for (text, visible) in [
            ("tool.uv.environments = ['value']", true),
            ("tool = { uv = { 'environments' = ['value'] } }", true),
            (
                "tool = { private = 123456, uv = { environments = ['value'] } }",
                false,
            ),
            (
                "tool = { uv = { environments = ['value'] }, private = false }",
                false,
            ),
            ("tool.uv.environments = ['value'] # comment", false),
            ("tool.uv.environments = [\n 'value', # comment\n]", false),
            ("tool.uv.environments = ['# inside a string']", true),
            (
                "tool = { private = 123456, uv = { environments = [\n 'value'\n] } }",
                true,
            ),
        ] {
            let source = uv_errors::SourceFile::new("pyproject.toml", text);
            let map = SourceMap::parse(text)?;
            let path = [Key("tool"), Key("uv"), Key("environments"), Index(0)];
            let scope = map.declaration_scope(&path[..3]);
            let item = map.span(&path).expect("first array item");
            assert_eq!(scope.can_show(&source, &item), visible, "{text}");
        }
        Ok(())
    }
}
