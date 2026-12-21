//! A cached solution still depends on every local source the solve checked,
//! including sources it visited while backtracking. Repeat existence checks
//! for absolute directory URLs. Give up on recording if we observe any
//! other kind of source or compare live resources.

use std::{cell::RefCell, mem, sync::Arc};

use rustc_hash::FxHashSet;

use uv_distribution_types::{DirectorySourceDist, Error};

/// Intern directory values while preserving the order and multiplicity of visits.
pub(super) type DirectoryChecks = Vec<Arc<DirectorySourceDist>>;

struct Failure {
    successful: std::vec::IntoIter<Arc<DirectorySourceDist>>,
    directory: Arc<DirectorySourceDist>,
    error: Error,
}

#[derive(Default)]
enum Mode {
    #[default]
    Ordinary,
    Recording(DirectoryChecks),
    Failed(Box<Failure>),
}

impl Mode {
    /// Return the next result we observed while trying to reuse this fork.
    /// Discard the remaining observations on any different source query.
    fn observed(&mut self, directory: &DirectorySourceDist) -> Option<Result<(), Error>> {
        let Self::Failed(failure) = self else {
            return None;
        };
        if let Some(previous) = failure.successful.next() {
            if previous.as_ref() == directory {
                return Some(Ok(()));
            }
            *self = Self::Ordinary;
            return None;
        }
        if let Self::Failed(failure) = mem::take(self)
            && failure.directory.as_ref() == directory
        {
            return Some(Err(failure.error));
        }
        None
    }
}

#[derive(Default)]
pub(super) struct SourceChecks {
    mode: RefCell<Mode>,
    known: RefCell<FxHashSet<Arc<DirectorySourceDist>>>,
}

impl SourceChecks {
    pub(super) fn start(&self) {
        self.mode.replace(Mode::Recording(Vec::new()));
    }

    pub(super) fn finish(&self) -> Option<DirectoryChecks> {
        match self.mode.take() {
            Mode::Recording(checks) => Some(checks),
            Mode::Ordinary | Mode::Failed(_) => None,
        }
    }

    pub(super) fn discard(&self) {
        self.mode.replace(Mode::Ordinary);
    }

    pub(super) fn ensure_exists(&self, directory: &DirectorySourceDist) -> Result<(), Error> {
        let mut mode = self.mode.borrow_mut();
        if let Some(result) = mode.observed(directory) {
            return result;
        }
        directory.ensure_exists()?;
        if let Mode::Recording(checks) = &mut *mode {
            let mut known = self.known.borrow_mut();
            if let Some(entry) = known.get(directory) {
                checks.push(entry.clone());
            } else {
                let entry = Arc::new(directory.clone());
                checks.push(entry.clone());
                known.insert(entry);
            }
        }
        Ok(())
    }

    pub(super) fn repeat(&self, checks: &mut DirectoryChecks) -> bool {
        for (i, directory) in checks.iter().enumerate() {
            if let Err(error) = directory.ensure_exists() {
                let directory = directory.clone();
                let mut successful = mem::take(checks);
                successful.truncate(i);

                // Resolve this fork normally to preserve the complete diagnostic.
                // Keep the results we just observed, including the failure,
                // since a missing directory could already have reappeared.
                self.mode.replace(Mode::Failed(Box::new(Failure {
                    successful: successful.into_iter(),
                    directory,
                    error,
                })));
                return false;
            }
        }
        true
    }
}
