use std::error::Error;
use std::ops::Range;
use std::sync::Arc;

use uv_errors::{Diagnostic, SourceFile, SourceSnippet};
use uv_toml::{ParseError, SourceMap, SourcePathSegment::Key};

use crate::{Pep723Error, ScriptTag};

/// Resolve presentation for a PEP 723 metadata error without changing its source chain.
pub fn diagnostic_for_error<'a>(error: &'a (dyn Error + 'static)) -> Option<Diagnostic<'a>> {
    let error = error
        .downcast_ref::<Pep723Error>()
        .or_else(|| error.downcast_ref::<Box<Pep723Error>>().map(Box::as_ref))
        .or_else(|| error.downcast_ref::<Arc<Pep723Error>>().map(Arc::as_ref))?;
    match error {
        Pep723Error::Toml(error) => {
            error.diagnostic(error.original().message(), error.original().span())
        }
        Pep723Error::UnclosedBlock
        | Pep723Error::UnclosedBlockTrailingContent
        | Pep723Error::DuplicateBlock
        | Pep723Error::MissingTag
        | Pep723Error::Io(_)
        | Pep723Error::Utf8(_)
        | Pep723Error::InvalidFilename(_) => None,
    }
}

impl ScriptTag {
    /// Locate the default index in the original commented metadata block.
    pub fn index_location(
        &self,
        contents: &[u8],
        name: &str,
    ) -> (SourceSnippet<'static>, Option<Range<usize>>) {
        self.locate_index(contents, name).map_or_else(
            || (SourceSnippet::new(SourceFile::new(name, "")), None),
            |(source, range)| (source, Some(range)),
        )
    }

    fn locate_index(
        &self,
        contents: &[u8],
        name: &str,
    ) -> Option<(SourceSnippet<'static>, Range<usize>)> {
        let map = SourceMap::parse(&self.metadata).ok()?;
        let path = [Key("tool"), Key("uv"), Key("index-url")];
        let range = map.span(&path)?;
        let source = self.source.file(&self.metadata, contents, name)?;
        let mut snippet = SourceSnippet::new(source);
        // Check the unprefixed TOML, where comments and adjacent keys are visible
        // to the TOML lexer, before showing the physical script line.
        if map.string(&path)?.contains(['@', '?', '#', '$'])
            || !map
                .declaration_scope(&path)
                .can_show(&SourceFile::new(name, self.metadata.as_str()), &range)
        {
            snippet = snippet.without_source_text();
        }
        Some((snippet, self.source.map_span(&self.metadata, range)?))
    }
}

/// Coordinates from normalized metadata to its original, commented script lines.
#[derive(Debug, Clone)]
pub(super) struct MetadataSourceMap {
    source_range: Range<usize>,
    line_start: usize,
    lines: Vec<MetadataLine>,
    metadata_len: usize,
    eof: usize,
}

#[derive(Debug, Clone)]
struct MetadataLine {
    metadata: Range<usize>,
    content: Range<usize>,
    line_end: usize,
}

impl MetadataSourceMap {
    pub(super) fn new(prelude: &str, opening: &str) -> Self {
        let start = prelude.len() + opening.len();
        let line_start = prelude
            .bytes()
            .chain(opening.bytes())
            .filter(|byte| *byte == b'\n')
            .count()
            + 1;
        Self {
            source_range: start..start,
            line_start,
            lines: Vec::new(),
            metadata_len: 0,
            eof: 0,
        }
    }

    /// Record the bytes copied from a physical line and the newline appended to the metadata.
    pub(super) fn push_line(&mut self, physical_len: usize, prefix_len: usize, content_len: usize) {
        let content_start = self.eof + prefix_len;
        let line_end = self.eof + physical_len;
        self.lines.push(MetadataLine {
            metadata: self.metadata_len..self.metadata_len + content_len,
            content: content_start..content_start + content_len,
            line_end,
        });
        self.metadata_len += content_len + 1;
        self.eof = line_end;
    }

    /// Include the selected closing delimiter in the source excerpt for errors at EOF.
    pub(super) fn close(&mut self, index: usize) {
        let closing = &self.lines[index];
        self.source_range.end = self.source_range.start + closing.line_end;
        // The extractor appends a newline even for an empty block.
        self.metadata_len = closing.metadata.start.max(1);
        self.lines.truncate(index);
        self.eof = self.lines.last().map_or(0, |line| line.line_end);
    }

    pub(super) fn parse_error(
        &self,
        error: toml::de::Error,
        metadata: &str,
        script: &[u8],
        name: impl Into<Arc<str>>,
    ) -> ParseError<toml::de::Error> {
        let span = error.span().and_then(|span| self.map_span(metadata, span));
        let source = self.file(metadata, script, name);
        if let (Some(span), Some(source)) = (span, source) {
            let message = uv_toml::redact_message(error.message(), metadata).into_owned();
            ParseError::new_with_span(
                error,
                source,
                self.source_range.start,
                span,
                message.into_boxed_str(),
            )
        } else {
            error.into()
        }
    }

    fn file(&self, metadata: &str, script: &[u8], name: impl Into<Arc<str>>) -> Option<SourceFile> {
        let text = std::str::from_utf8(script.get(self.source_range.clone())?).ok()?;
        SourceFile::new(name, text)
            .with_line_start(self.line_start)
            .with_mapped_url_redactions(metadata, |range| self.map_span(metadata, range))
    }

    fn map_span(&self, metadata: &str, span: Range<usize>) -> Option<Range<usize>> {
        if metadata.len() != self.metadata_len || metadata.get(span.clone()).is_none() {
            return None;
        }
        if self.lines.is_empty() {
            return Some(self.eof..self.eof);
        }
        let start = self.map_start(span.start)?;
        let end = if span.is_empty() {
            start
        } else {
            self.map_end(span.end)?
        };
        (start <= end).then_some(start..end)
    }

    /// At a line boundary, a starting span skips that line's removed comment prefix.
    fn map_start(&self, offset: usize) -> Option<usize> {
        if offset == self.metadata_len {
            return Some(self.eof);
        }
        let line = self
            .lines
            .iter()
            .rev()
            .find(|line| line.metadata.start <= offset)?;
        if offset <= line.metadata.end {
            line.content.start.checked_add(offset - line.metadata.start)
        } else if offset == line.metadata.end.checked_add(1)? {
            Some(line.line_end)
        } else {
            None
        }
    }

    /// An ending span at the same boundary includes the previous newline, not the next prefix.
    fn map_end(&self, offset: usize) -> Option<usize> {
        if offset == 0 {
            return self.map_start(offset);
        }
        let line = self.lines.iter().find(|line| {
            offset >= line.metadata.start && offset <= line.metadata.end.saturating_add(1)
        })?;
        if offset <= line.metadata.end {
            line.content.start.checked_add(offset - line.metadata.start)
        } else {
            Some(line.line_end)
        }
    }
}

#[cfg(test)]
mod tests {
    use insta::{assert_debug_snapshot, assert_snapshot};

    use crate::ScriptTag;

    #[test]
    fn script_span_mapping() {
        let script = "#!/usr/bin/env python3\r\n# /// script\r\n# title = 'café'\r\n#\r\n# dependencies = [\r\n#   'bad ???',\r\n# ]\r\n# ///\r\nprint('not metadata')\r\n";
        let tag = ScriptTag::parse(script.as_bytes())
            .expect("valid script block")
            .expect("script metadata");
        let source = &tag.source;
        let text = &script[source.source_range.clone()];
        let word = tag.metadata.find("café").expect("Unicode value");
        let dependencies = tag.metadata.find("dependencies").expect("dependency array");
        let bad_requirement = tag.metadata.find("bad ???").expect("invalid requirement");
        let mapped = source
            .map_span(&tag.metadata, dependencies..bad_requirement + 7)
            .expect("multiline source span");

        assert_snapshot!(&text[mapped], @r"
        dependencies = [
        #   'bad ???
        ");
        assert_debug_snapshot!((
            source.line_start,
            source.map_span(&tag.metadata, word..word + "café".len()).map(|span| &text[span]),
            source.map_span(&tag.metadata, tag.metadata.len()..tag.metadata.len()).map(|span| &text[span.start..]),
            source.map_span(&tag.metadata, word + 4..word + 5),
            source.map_span(&tag.metadata, tag.metadata.len()..tag.metadata.len() + 1),
        ), @r##"
        (
            3,
            Some(
                "café",
            ),
            Some(
                "# ///\r\n",
            ),
            None,
            None,
        )
        "##);

        for line in &source.lines {
            assert_eq!(
                source.map_span(&tag.metadata, line.metadata.clone()),
                Some(line.content.clone()),
            );
            assert_eq!(
                source.map_span(&tag.metadata, line.metadata.end..line.metadata.end + 1),
                Some(line.content.end..line.line_end),
            );
        }
    }

    #[test]
    fn script_span_mapping_keeps_block_precedence() {
        let script = "# /// script\n#\n# ///\n#\n# ///\nprint('after')\n";
        let tag = ScriptTag::parse(script.as_bytes())
            .expect("valid script block")
            .expect("script metadata");
        let source = &tag.source;
        let text = &script[source.source_range.clone()];
        let slash = tag.metadata.find("///").expect("embedded delimiter");
        assert_debug_snapshot!((
            &tag.metadata,
            source.map_span(&tag.metadata, slash..slash + 3).map(|span| &text[span]),
            source.map_span(&tag.metadata, tag.metadata.len()..tag.metadata.len()).map(|span| &text[span.start..]),
        ), @r##"
        (
            "\n///\n\n",
            Some(
                "///",
            ),
            Some(
                "# ///\n",
            ),
        )
        "##);
    }

    #[test]
    fn script_span_mapping_empty_and_mismatched_input() {
        let script = "# /// script\n# ///";
        let tag = ScriptTag::parse(script.as_bytes())
            .expect("valid script block")
            .expect("script metadata");
        let source = &tag.source;
        assert_debug_snapshot!((
            source.map_span(&tag.metadata, 0..1),
            source.map_span(&tag.metadata, 1..1),
            source.map_span("different", 0..1),
            source.map_span(&tag.metadata, 2..2),
        ), @"
        (
            Some(
                0..0,
            ),
            Some(
                0..0,
            ),
            None,
            None,
        )
        ");
    }

    #[test]
    fn script_source_does_not_affect_equality() {
        let script = "# /// script\n# dependencies = []\n# ///\n";
        let crlf = script.replace('\n', "\r\n");
        assert_eq!(
            ScriptTag::parse(script.as_bytes()).expect("LF script"),
            ScriptTag::parse(crlf.as_bytes()).expect("CRLF script"),
        );
    }
}
