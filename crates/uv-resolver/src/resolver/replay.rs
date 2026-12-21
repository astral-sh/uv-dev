//! Reuse an initial fork and all its descendants once solving them adds
//! no preferences and leaves the graph's edge markers unchanged.

use std::ops::Range;

use rustc_hash::FxHashMap;

use crate::resolver::{
    PendingFork,
    source_checks::{DirectoryChecks, SourceChecks},
};

struct Solved {
    range: Range<usize>,
    checks: DirectoryChecks,
}

#[derive(Default)]
pub(super) struct ForkCache {
    /// Map each initial fork to the last occurrence of its environment in solve order.
    keys: Vec<usize>,
    /// The output marker range for each reusable solution.
    solved: FxHashMap<usize, Solved>,
    /// Key and first output marker of the initial fork currently being solved.
    recording: Option<(usize, usize)>,
}

impl ForkCache {
    pub(super) fn new(pending: &[PendingFork<'_>]) -> Option<Self> {
        if pending.len() < 2 {
            return None;
        }

        // Initial forks run in reverse order. Group them by marker, but only
        // enable replay if each marker identifies a single set of solver inputs.
        let mut groups = FxHashMap::default();
        let mut keys = Vec::with_capacity(pending.len());
        for (index, fork) in pending.iter().enumerate() {
            let marker = fork.state.env.try_universal_markers()?;
            let key = *groups.entry(marker).or_insert(index);
            let other = &pending[key].state;
            if fork.state.env != other.env
                || fork.state.python_requirement != other.python_requirement
            {
                return None;
            }
            keys.push(key);
        }
        (groups.len() < pending.len()).then(|| Self {
            keys,
            ..Self::default()
        })
    }

    /// At each initial fork, all descendants of the previous one have finished,
    /// so the number of pending forks is once again the original stack index.
    /// Replay the entire range of output markers, including any child forks.
    pub(super) fn begin(
        &mut self,
        index: usize,
        end: usize,
        sources: &SourceChecks,
    ) -> Option<Range<usize>> {
        let checks = sources.finish();
        if let Some((key, start)) = self.recording.take()
            && let Some(checks) = checks
        {
            self.solved.insert(
                key,
                Solved {
                    range: start..end,
                    checks,
                },
            );
        }
        let key = self.keys[index];
        if let Some(previous) = self.solved.get_mut(&key) {
            if !sources.repeat(&mut previous.checks) {
                self.solved.remove(&key);
                return None;
            }
            let range = previous.range.clone();
            if key == index {
                self.solved.remove(&key);
            }
            return Some(range);
        }
        if key != index {
            self.recording = Some((key, end));
            sources.start();
        }
        None
    }

    pub(super) fn finish_fork(
        &mut self,
        preferences_changed: bool,
        edges_changed: bool,
        sources: &SourceChecks,
    ) {
        // A new preference can affect any later solve, even if this fork never repeats.
        // Edge coverage only grows, so new edges leave earlier solutions valid.
        if preferences_changed {
            self.solved.clear();
        }
        if (preferences_changed || edges_changed) && self.recording.take().is_some() {
            sources.discard();
        }
    }
}
