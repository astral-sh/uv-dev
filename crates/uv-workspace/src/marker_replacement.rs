use std::fmt;
use std::ops::Range;

use uv_errors::{Hint, SourceEdit, SourceFile, SourceSuggestion, SuggestionApplicability};
use uv_pep440::VersionSpecifier;
use uv_pep508::{MarkerExpression, MarkerTree, MarkerValueVersion};

/// A marker from a rejected declaration. Its string literals may include URLs.
pub struct MarkerLabel(pub MarkerTree);

impl fmt::Display for MarkerLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.try_to_string() {
            Some(value) => f.write_str(&uv_redacted::redact_source_urls(&value)),
            None => f.write_str("true"),
        }
    }
}

impl fmt::Debug for MarkerLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string(), f)
    }
}

/// A change to one marker that makes a set of declarations disjoint.
#[derive(Debug)]
pub struct MarkerReplacement {
    index: usize,
    original: MarkerLabel,
    value: String,
    pub(crate) suggestion: Option<SourceSuggestion>,
}

impl MarkerReplacement {
    /// A single edit must change one of the two overlapping markers. Prefer narrowing
    /// the later declaration, keeping the earlier declaration as written.
    pub fn for_overlap(
        first: usize,
        second: usize,
        declarations: &[MarkerTree],
        requires_python: &[VersionSpecifier],
    ) -> Option<Self> {
        Self::for_overlap_in(
            first,
            second,
            declarations,
            |marker| Some(*marker),
            requires_python,
        )
    }

    /// Narrow a marker within a scope while retaining the indices in the original declaration list.
    pub(crate) fn for_overlap_in<T>(
        first: usize,
        second: usize,
        declarations: &[T],
        marker_in_scope: impl Fn(&T) -> Option<MarkerTree>,
        requires_python: &[VersionSpecifier],
    ) -> Option<Self> {
        // The resolver's Python bounds span excluded versions. A proposed
        // environment must contain a version allowed by every specifier.
        let mut environments = MarkerTree::TRUE;
        for specifier in requires_python {
            environments = environments.and(MarkerTree::expression(MarkerExpression::Version {
                key: MarkerValueVersion::PythonFullVersion,
                specifier: specifier.clone(),
            }));
        }
        let narrow = |index| {
            let (before, rest) = declarations.split_at_checked(index)?;
            let (original, after) = rest.split_first()?;
            let original = marker_in_scope(original)?;
            let others = before.iter().chain(after).filter_map(&marker_in_scope);
            Self::narrow(index, original, others, environments)
        };
        narrow(second).or_else(|| narrow(first))
    }

    fn narrow(
        index: usize,
        original: MarkerTree,
        others: impl Iterator<Item = MarkerTree>,
        environments: MarkerTree,
    ) -> Option<Self> {
        let mut covered = MarkerTree::FALSE;
        for marker in others {
            // All other declarations have to work together without an edit.
            if !covered.is_disjoint(marker) || marker.is_disjoint(environments) {
                return None;
            }
            covered = covered.or(marker);
        }
        let restriction = original.and(covered.negate());
        if restriction.is_disjoint(environments) {
            return None;
        }
        let value = restriction.try_to_string()?;
        // A replacement must be safe to show verbatim in the hint and exact edit.
        if !uv_redacted::url_redaction_ranges(&value).is_empty()
            || value.parse::<MarkerTree>().ok()? != restriction
        {
            return None;
        }
        Some(Self {
            index,
            original: MarkerLabel(original),
            value,
            suggestion: None,
        })
    }

    /// Index of the declaration to narrow in the original list.
    pub fn index(&self) -> usize {
        self.index
    }

    /// Locate the complete marker string in the validated TOML document.
    pub fn locate(&mut self, source: &SourceFile, range: Range<usize>) {
        let replacement = toml_edit::Value::from(self.value.as_str()).to_string();
        self.suggestion = SourceSuggestion::new(
            source.clone(),
            [SourceEdit::new(range, replacement)],
            SuggestionApplicability::DisplayOnly,
        );
    }

    pub fn hint(&self) -> Hint<'static> {
        if let Some(suggestion) = &self.suggestion {
            Hint::new(format!("restrict this marker to `{}`", self.value))
                .with_suggestion(suggestion.clone())
        } else {
            Hint::new(format!("replace `{}` with `{}`", self.original, self.value))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MarkerLabel, MarkerReplacement};
    use uv_pep508::MarkerTree;

    #[test]
    fn credentials_in_marker_literals() {
        let linux = "sys_platform == 'linux'".parse::<MarkerTree>().unwrap();
        let url = "sys_platform == 'https://user:secret@example.org'"
            .parse::<MarkerTree>()
            .unwrap();
        let label = MarkerLabel(url);
        assert_eq!(label.0, url);
        assert_eq!(
            label.to_string(),
            "sys_platform == 'https://user:******@example.org'"
        );
        assert!(!format!("{label:?}").contains("secret"));

        let markers = [linux, linux.or(url)];
        assert!(MarkerReplacement::for_overlap(0, 1, &markers, &[]).is_none());

        // Narrowing the other way leaves a public value that can be offered verbatim.
        let markers = [url, linux.or(url)];
        let replacement = MarkerReplacement::for_overlap(0, 1, &markers, &[]).unwrap();
        assert_eq!(replacement.value, "sys_platform == 'linux'");
        assert!(!format!("{replacement:?}").contains("secret"));
    }
}
