use crate::{LockMismatchReason, LockResult};

/// Observes facts about the lockfile as it is read and resolved.
pub trait LockReporter {
    fn missing(&mut self);

    fn mismatch(&mut self, reason: &LockMismatchReason);

    /// Resolution established the replacement, before any attempt to write it.
    fn resolved(&mut self, result: &LockResult);
}

impl LockReporter for () {
    fn missing(&mut self) {}
    fn mismatch(&mut self, _: &LockMismatchReason) {}
    fn resolved(&mut self, _: &LockResult) {}
}
