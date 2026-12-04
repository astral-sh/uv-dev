use std::borrow::Cow;
use std::error::Error;
use std::fmt::{self, Write};

use owo_colors::OwoColorize;

use crate::line_wrap::wrap_text;
use crate::source::{SourceLevel, SourceSnippet, write_snippets, write_suggestion};
use crate::{HintOrdering, HintPrefix, Hints};

/// User-facing presentation data for one error in a source chain.
///
/// This does not replace the error or its sources. Unrecognized error types continue to use
/// their [`fmt::Display`] implementation.
#[derive(Default)]
pub struct Diagnostic<'a> {
    pub(crate) context: bool,
    pub(crate) message: Option<Cow<'a, str>>,
    pub(crate) snippets: Vec<SourceSnippet<'a>>,
    pub(crate) info: Vec<Info<'a>>,
    pub(crate) hints: Hints<'a>,
    pub(crate) source: Option<Box<Self>>,
}

impl<'a> Diagnostic<'a> {
    /// Override the displayed message for this error.
    pub fn new(message: impl Into<Cow<'a, str>>) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::default()
        }
    }

    /// Attach this wrapper's details to its source and lead with the source's message.
    ///
    /// If the error has no source, its own message is displayed.
    pub fn context() -> Self {
        Self {
            context: true,
            ..Self::default()
        }
    }

    /// Attach additional context to this error.
    #[must_use]
    pub fn with_info(mut self, info: Info<'a>) -> Self {
        self.info.push(info);
        self
    }

    /// Attach actionable suggestions owned by this error.
    ///
    /// All hints are rendered after the complete error chain, grouped by [`HintOrdering`].
    #[must_use]
    pub fn with_hints(mut self, hints: Hints<'a>) -> Self {
        self.hints.extend(hints);
        self
    }

    /// Show an annotated source location for this error.
    #[must_use]
    pub fn with_snippet(mut self, snippet: SourceSnippet<'a>) -> Self {
        self.snippets.push(snippet);
        self
    }

    /// Supply presentation data for the next error returned by [`Error::source`].
    ///
    /// This takes precedence over the diagnostic resolver's message and source presentation for
    /// that error. Information and hints owned by the source error are retained, followed by any
    /// supplied here. This does not add a source to the error chain, and is ignored if there is no
    /// next source.
    #[must_use]
    pub fn with_source(mut self, source: Self) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// Use another message and source presentation without discarding owned context or advice.
    ///
    /// Information from this diagnostic precedes information from `presentation`. Hints are
    /// merged using their usual ordering and duplicate-suggestion rules. The supplied presentation
    /// controls the displayed message, source snippets, and next-source override.
    #[must_use]
    pub(crate) fn with_presentation_override(mut self, mut presentation: Self) -> Self {
        self.info.append(&mut presentation.info);
        presentation.info = self.info;
        self.hints.extend(presentation.hints);
        presentation.hints = self.hints;
        presentation
    }
}

/// Additional context, rather than a cause or an actionable hint.
pub struct Info<'a> {
    pub(crate) message: Cow<'a, str>,
    pub(crate) details: Option<Cow<'a, str>>,
    pub(crate) snippets: Vec<SourceSnippet<'a>>,
}

impl<'a> Info<'a> {
    /// Create an informational statement.
    pub fn new(message: impl Into<Cow<'a, str>>) -> Self {
        Self {
            message: message.into(),
            details: None,
            snippets: Vec::new(),
        }
    }

    /// Attach a block of text, retaining its authored line breaks and indentation.
    /// Terminal control characters are escaped when the block is rendered.
    #[must_use]
    pub fn with_details(mut self, details: impl Into<Cow<'a, str>>) -> Self {
        self.details = Some(details.into());
        self
    }

    /// Show an annotated source location for this context.
    #[must_use]
    pub fn with_snippet(mut self, snippet: SourceSnippet<'a>) -> Self {
        self.snippets.push(snippet);
        self
    }
}

/// Resolve presentation data for a concrete error type.
pub type DiagnosticFn = for<'a> fn(&'a (dyn Error + 'static)) -> Option<Diagnostic<'a>>;

pub(crate) fn write_hints(
    stream: &mut impl Write,
    hints: &Hints<'_>,
    width: Option<usize>,
) -> fmt::Result {
    for hint in [HintOrdering::First, HintOrdering::Any, HintOrdering::Last]
        .into_iter()
        .flat_map(|ordering| hints.iter_for_ordering(ordering))
    {
        // Authored multiline hints can include configuration examples with significant breaks.
        let wrapped;
        let message = if hint.message.contains('\n') {
            hint.message.as_ref()
        } else {
            // Reserve the width of "hint: " on the first and continuation lines.
            let indent = "      ";
            wrapped = wrap_text(&hint.message, width, indent, indent, "");
            wrapped.trim()
        };
        writeln!(stream, "\n{HintPrefix} {message}")?;
        if let Some(suggestion) = &hint.suggestion {
            write_suggestion(stream, suggestion, width)?;
        }
    }
    Ok(())
}

pub(crate) fn write_info(
    stream: &mut impl Write,
    info: &[Info<'_>],
    width: Option<usize>,
) -> fmt::Result {
    for info in info {
        // Multiline explanations can include parser input followed by an aligned caret.
        let message = wrap_text(
            &info.message,
            width
                .filter(|_| !info.message.contains('\n'))
                .map(|width| width.saturating_sub(8)),
            "",
            "",
            "",
        );
        let mut lines = message.lines();
        writeln!(
            stream,
            "  {}{} {}",
            "info".cyan().bold(),
            ":".bold(),
            lines.next().unwrap_or_default().trim(),
        )?;
        for line in lines {
            if line.trim().is_empty() {
                writeln!(stream)?;
            } else {
                writeln!(stream, "        {line}")?;
            }
        }
        if let Some(details) = info
            .details
            .as_deref()
            .filter(|details| !details.is_empty())
        {
            let details = normalize_details(details);
            let details = wrap_text(
                &details,
                width.map(|width| width.saturating_sub(6)),
                "",
                "",
                "",
            );
            writeln!(stream, "    {}", "|".cyan().bold())?;
            for line in details.lines() {
                if line.trim().is_empty() {
                    writeln!(stream, "    {}", "|".cyan().bold())?;
                } else {
                    writeln!(stream, "    {} {line}", "|".cyan().bold())?;
                }
            }
            writeln!(stream, "    {}", "|".cyan().bold())?;
        }
        write_snippets(stream, &info.snippets, width, SourceLevel::Info)?;
    }
    Ok(())
}

/// Keep untrusted text inside its diagnostic gutter, including on ANSI-capable terminals.
fn normalize_details(details: &str) -> Cow<'_, str> {
    if !details.chars().any(|character| {
        (character.is_control() && character != '\n') || is_layout_control(character)
    }) {
        return Cow::Borrowed(details);
    }

    let mut normalized = String::with_capacity(details.len());
    let mut characters = details.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' if characters.peek() == Some(&'\n') => {
                characters.next();
                normalized.push('\n');
            }
            '\n' => normalized.push('\n'),
            '\t' => normalized.push_str("    "),
            character if character.is_control() => normalized.extend(character.escape_debug()),
            character if is_layout_control(character) => {
                normalized.extend(character.escape_unicode());
            }
            character => normalized.push(character),
        }
    }
    Cow::Owned(normalized)
}

pub(crate) fn is_layout_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}
