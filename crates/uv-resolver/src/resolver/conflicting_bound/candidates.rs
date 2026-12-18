//! Explain a history with both yanks and dependency conflicts using only the facts in the proof.

use std::ops::{Bound::Unbounded, RangeBounds};

use itertools::Itertools;

use uv_pep440::Version;

use super::{History, Versions, quote_requirement};

const MAX_YANK_GROUPS: usize = 3;

#[derive(Clone, PartialEq)]
enum Fact {
    Requires(String),
    Yanked(String),
}

impl History<'_> {
    /// List the yanks in the summary and show all rejections in release order with `-v`.
    pub(super) fn release_details(&self, known: &[Version]) -> Option<(String, String)> {
        let (parent, requested) = self.parent;
        let (child, _) = self.child;

        // PubGrub widens sets across gaps between candidates. Use positions in
        // that same candidate list so a gap can't appear to contain a yanked release.
        let mut rows = Vec::new();
        let mut record = |versions: Versions<'_>, fact: Fact| {
            for (low, high) in versions.intersection(requested).iter() {
                let start = known.partition_point(|v| !(low, Unbounded).contains(v));
                let end = known.partition_point(|v| (Unbounded, high).contains(v));
                if start < end {
                    rows.push((start..end, fact.clone()));
                }
            }
        };
        for (releases, required) in &self.edges {
            record(releases, Fact::Requires(quote_requirement(required)?));
        }
        for (releases, reason) in &self.yanks {
            record(releases, Fact::Yanked(reason.to_string()));
        }
        rows.sort_unstable_by_key(|(indices, _)| indices.start);
        if rows
            .iter()
            .tuple_windows()
            .any(|((a, _), (b, _))| a.end > b.start)
        {
            return None;
        }

        let mut yanks = Vec::new();
        let mut omitted = 0;
        let mut has_dependency = false;
        let mut details = Vec::new();
        for run in rows.chunk_by(|(a, first), (b, second)| a.end == b.start && first == second) {
            let (indices, fact) = run.first()?;
            let releases = &known[indices.start..run.last()?.0.end];
            let versions = match releases {
                [] => return None,
                [version] => version.to_string(),
                [a, b] => format!("{a} and {b}"),
                [first, .., last] => format!("{first} through {last}"),
            };
            let detail = match fact {
                Fact::Requires(specs) => {
                    has_dependency = true;
                    let verb = if releases.len() == 1 {
                        "requires"
                    } else {
                        "require"
                    };
                    format!("{parent} {versions} {verb} {child}{specs}.")
                }
                Fact::Yanked(reason) => {
                    let verb = if releases.len() == 1 { "was" } else { "were" };
                    let line = format!("{parent} {versions} {verb} {reason}.");
                    if yanks.len() < MAX_YANK_GROUPS {
                        yanks.push(line.clone());
                    } else {
                        omitted += releases.len();
                    }
                    line
                }
            };
            details.push(detail);
        }
        if yanks.is_empty() || !has_dependency {
            return None;
        }
        if omitted > 0 {
            let subject = if omitted == 1 {
                "release was"
            } else {
                "releases were"
            };
            yanks.push(format!(
                "{omitted} more {subject} yanked. Run with `--verbose` to see all yank details."
            ));
        }
        Some((yanks.join("\n"), details.join("\n")))
    }
}
