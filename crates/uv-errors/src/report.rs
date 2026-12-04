use std::borrow::Cow;
use std::error::Error;

use crate::{Diagnostic, DiagnosticFn};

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
pub(crate) fn resolve_error_chain<'a>(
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

pub(crate) struct ResolvedSources<'a> {
    previous: &'a (dyn Error + 'static),
    resolver: Option<DiagnosticFn>,
    source_override: Option<Box<Diagnostic<'a>>>,
}

impl<'a> ResolvedSources<'a> {
    fn resolve(&mut self, mut error: &'a (dyn Error + 'static)) -> ResolvedError<'a> {
        let mut contexts = Vec::new();
        loop {
            let mut diagnostic = self
                .source_override
                .take()
                .map(|source| *source)
                .or_else(|| self.resolver.and_then(|resolver| resolver(error)))
                .unwrap_or_default();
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
