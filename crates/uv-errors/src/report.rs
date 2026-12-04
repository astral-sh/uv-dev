use std::borrow::Cow;
use std::error::Error;

use crate::{Diagnostic, DiagnosticFn};

/// Resolve guidance once so both renderers attribute it to the same owner.
pub(crate) fn resolve_report<'a>(
    error: &'a (dyn Error + 'static),
    resolver: Option<DiagnosticFn>,
    hints: crate::Hints<'_>,
) -> Vec<ResolvedError<'a>> {
    let (mut root, sources) = resolve_error_chain(error, resolver);
    root.diagnostic.hints.extend(hints);
    let mut errors = std::iter::once(root).chain(sources).collect::<Vec<_>>();
    // A contextual wrapper can forward advice from its source. Emit the
    // advice once, at its innermost owner, using the terminal merge rules.
    for i in (0..errors.len()).rev() {
        let (owners, sources) = errors.split_at_mut(i + 1);
        let hints = &mut owners[i].diagnostic.hints;
        hints.explanations.retain(|message| {
            !sources
                .iter()
                .any(|source| source.diagnostic.hints.explanations.contains(message))
        });
        hints.advice.retain(|hint| {
            !sources
                .iter_mut()
                .any(|source| source.diagnostic.hints.merge_existing(hint))
        });
    }
    for node in &mut errors {
        let diagnostic = &mut node.diagnostic;
        diagnostic.info.extend(
            diagnostic
                .hints
                .explanations
                .drain(..)
                .map(crate::Info::new),
        );
    }
    errors
}

/// One actual error node and the presentation selected for it.
pub(crate) struct ResolvedError<'a> {
    error: &'a (dyn Error + 'static),
    pub(crate) diagnostic: Diagnostic<'a>,
}

impl ResolvedError<'_> {
    pub(crate) fn message(&self) -> Cow<'_, str> {
        self.diagnostic
            .message
            .as_deref()
            .map_or_else(|| Cow::Owned(self.error.to_string()), Cow::Borrowed)
    }
}

/// Resolve the root and lazily walk its source chain, folding contextual wrappers.
///
/// A presentation override applies to the next actual source. It cannot invent a source or erase
/// hints owned by that source.
fn resolve_error_chain<'a>(
    error: &'a (dyn Error + 'static),
    resolver: Option<DiagnosticFn>,
) -> (ResolvedError<'a>, ResolvedSources<'a>) {
    let mut sources = ResolvedSources {
        previous: error,
        resolver,
        source_override: None,
    };
    let main = sources.resolve(error);
    (main, sources)
}

struct ResolvedSources<'a> {
    previous: &'a (dyn Error + 'static),
    resolver: Option<DiagnosticFn>,
    source_override: Option<Box<Diagnostic<'a>>>,
}

impl<'a> ResolvedSources<'a> {
    fn resolve(&mut self, mut error: &'a (dyn Error + 'static)) -> ResolvedError<'a> {
        let mut contexts = Vec::new();
        loop {
            let native = self.resolver.and_then(|resolver| resolver(error));
            let mut diagnostic = match (self.source_override.take(), native) {
                (Some(presentation), Some(native)) => {
                    native.with_presentation_override(*presentation)
                }
                (Some(presentation), None) => *presentation,
                (None, native) => native.unwrap_or_default(),
            };
            self.source_override = diagnostic.source.take();

            if diagnostic.context
                && let Some(source) = error.source()
            {
                contexts.push(diagnostic);
                error = source;
                continue;
            }

            // Show the innermost location first, followed by each enclosing context.
            for context in contexts.into_iter().rev() {
                diagnostic.snippets.extend(context.snippets);
                diagnostic.info.extend(context.info);
                diagnostic.hints.extend(context.hints);
            }
            self.previous = error;
            return ResolvedError { error, diagnostic };
        }
    }
}

impl<'a> Iterator for ResolvedSources<'a> {
    type Item = ResolvedError<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.resolve(self.previous.source()?))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use insta::assert_debug_snapshot;

    use crate::{Diagnostic, Hint, Hints};

    use super::resolve_error_chain;

    #[derive(Debug, thiserror::Error)]
    #[error("outer")]
    struct Outer(#[source] Inner);

    #[derive(Debug, thiserror::Error)]
    #[error("inner")]
    struct Inner;

    fn diagnostic<'a>(error: &'a (dyn Error + 'static)) -> Option<Diagnostic<'a>> {
        error.downcast_ref::<Outer>()?;
        Some(
            Diagnostic::default().with_source(Diagnostic {
                hints: [Hint::new("same"), Hint::new("same")]
                    .into_iter()
                    .collect::<Hints<'_>>(),
                ..Diagnostic::default()
            }),
        )
    }

    #[test]
    fn source_override_without_native_metadata_keeps_its_hints() {
        let error = Outer(Inner);
        let (_, mut sources) = resolve_error_chain(&error, Some(diagnostic));
        let source = sources.next().expect("the actual source");
        assert!(source.error.is::<Inner>());
        assert!(sources.next().is_none());
        assert_debug_snapshot!(source.diagnostic.hints.iter().collect::<Vec<_>>(), @r#"
        [
            "same",
            "same",
        ]
        "#);
    }
}
