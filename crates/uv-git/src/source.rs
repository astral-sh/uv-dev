//! Git support is derived from Cargo's implementation.
//! Cargo is dual-licensed under either Apache 2.0 or MIT, at the user's choice.
//! Source: <https://github.com/rust-lang/cargo/blob/23eb492cf920ce051abfc56bbaf838514dc8365c/src/cargo/sources/git/source.rs>

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;

use anyhow::Result;
use tracing::{debug, instrument};

use uv_cache_key::cache_digest;
use uv_git_types::{GitOid, GitUrl};
use uv_redacted::SafeUrl;

use crate::credentials::GIT_STORE;
use crate::git::{GitDatabase, GitRemote};

/// A remote Git source that can be checked out locally.
pub(crate) struct GitSource {
    /// The Git reference from the manifest file.
    git: GitUrl,
    /// Repository and reference derived from a protected local declaration.
    report: Option<GitUrl>,
    /// Whether to disable SSL verification.
    disable_ssl: bool,
    /// Whether to operate without network connectivity.
    offline: bool,
    /// The path to the Git source database.
    cache: PathBuf,
    /// The reporter to use for this source.
    reporter: Option<oneshot::Sender<(SafeUrl, String)>>,
}

impl GitSource {
    /// Initialize a [`GitSource`] with the given Git URL, HTTP client, and cache path.
    pub(crate) fn new(
        git: GitUrl,
        report: Option<GitUrl>,
        cache: impl Into<PathBuf>,
        offline: bool,
    ) -> Self {
        Self {
            git,
            report,
            disable_ssl: false,
            offline,
            cache: cache.into(),
            reporter: None,
        }
    }

    /// Disable SSL verification for this [`GitSource`].
    #[must_use]
    pub(crate) fn dangerous(self) -> Self {
        Self {
            disable_ssl: true,
            ..self
        }
    }

    /// Notify the async caller when the checkout begins.
    #[must_use]
    pub(crate) fn with_reporter(self, reporter: oneshot::Sender<(SafeUrl, String)>) -> Self {
        Self {
            reporter: Some(reporter),
            ..self
        }
    }

    /// Fetch the underlying Git repository at the given revision.
    #[instrument(skip(self), fields(repository = %self.report.as_ref().unwrap_or(&self.git).url(), rev = ?self.git.precise()))]
    pub(crate) fn fetch(self) -> Result<Fetch> {
        let label = self.report.as_ref().unwrap_or(&self.git);
        let lfs_requested = self.git.lfs().enabled();

        // The path to the repo, within the Git database.
        let repository_digest = cache_digest(self.git.repository());
        let db_path = self.cache.join("db").join(repository_digest);

        // Authenticate the URL, if necessary.
        let remote = if let Some(credentials) = GIT_STORE.get(self.git.repository()) {
            Cow::Owned(credentials.apply(self.git.url().clone()))
        } else {
            Cow::Borrowed(self.git.url())
        };

        // Fetch the commit, if we don't already have it. Wrapping this section in a closure makes
        // it easier to short-circuit this in the cases where we do have the commit.
        let (db, actual_rev) = || -> Result<(GitDatabase, GitOid)> {
            let git_remote = GitRemote::new(remote.clone().into_owned(), self.report.clone());
            let maybe_db = git_remote.db_at(&db_path).ok();

            // If we have a locked revision, and we have a pre-existing database which has that
            // revision, then no update needs to happen.
            // When requested, we also check if LFS artifacts have been fetched and validated.
            if let (Some(rev), Some(db)) = (self.git.precise(), &maybe_db) {
                if db.contains(rev) && (!lfs_requested || db.contains_lfs_artifacts(rev)) {
                    debug!("Using existing Git source `{}`", label.url());
                    return Ok((
                        maybe_db
                            .unwrap()
                            .with_lfs_ready(lfs_requested.then_some(true)),
                        rev,
                    ));
                }
            }

            // ... otherwise, we use this state to update the Git database. Note that we still check
            // for being offline here, for example in the situation that we have a locked revision
            // but the database doesn't have it.
            debug!("Updating Git source `{}`", label.url());

            // Report the checkout operation to the reporter.
            if let Some(sender) = self.reporter {
                let _ = sender.send((
                    self.report
                        .as_ref()
                        .map_or(remote.as_ref(), GitUrl::url)
                        .clone(),
                    label.reference().as_rev().to_owned(),
                ));
            }

            let (db, actual_rev) = git_remote.checkout(
                &db_path,
                maybe_db,
                self.git.reference(),
                self.git.precise(),
                self.disable_ssl,
                self.offline,
                lfs_requested,
            )?;

            Ok((db, actual_rev))
        }()?;

        // Validate the resolved commit before checking out its contents.
        let git = self.git.clone().with_precise(actual_rev)?;

        // Don’t use the full hash, in order to contribute less to reaching the
        // path length limit on Windows.
        let short_id = db.to_short_id(actual_rev)?;

        let checkout_path = self
            .cache
            .join("checkouts")
            .join(git.repository().checkout_digest(lfs_requested))
            .join(short_id.as_str());

        // Check out `actual_rev` from the database to a scoped location on the
        // filesystem. This will use hard links and such to ideally make the
        // checkout operation here pretty fast.
        let checkout = db.copy_to(actual_rev, &checkout_path)?;

        Ok(Fetch {
            git,
            path: checkout_path,
            lfs_ready: checkout.lfs_ready().unwrap_or(false),
        })
    }
}

pub struct Fetch {
    /// The [`GitUrl`] reference that was fetched.
    git: GitUrl,
    /// The path to the checked out repository.
    path: PathBuf,
    /// Git LFS artifacts have been initialized (if requested).
    lfs_ready: bool,
}

impl Fetch {
    pub fn git(&self) -> &GitUrl {
        &self.git
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn lfs_ready(&self) -> &bool {
        &self.lfs_ready
    }
}

pub trait Reporter: Send + Sync {
    /// Callback to invoke when a repository checkout begins.
    fn on_checkout_start(&self, url: &SafeUrl, rev: &str) -> usize;

    /// Callback to invoke when a repository checkout completes.
    fn on_checkout_complete(&self, url: &SafeUrl, rev: &str, index: usize);

    /// Callback to invoke when a repository checkout fails or is abandoned.
    fn on_checkout_failed(&self, url: &SafeUrl, rev: &str, index: usize);
}

/// A checkout attempt that closes its operation on every exit path.
pub(crate) struct CheckoutGuard<'a> {
    reporter: &'a dyn Reporter,
    url: &'a SafeUrl,
    revision: &'a str,
    id: usize,
    completed: bool,
}

impl<'a> CheckoutGuard<'a> {
    pub(crate) fn new(reporter: &'a dyn Reporter, url: &'a SafeUrl, revision: &'a str) -> Self {
        Self {
            reporter,
            url,
            revision,
            id: reporter.on_checkout_start(url, revision),
            completed: false,
        }
    }

    pub(crate) fn complete(mut self, revision: &str) {
        self.reporter
            .on_checkout_complete(self.url, revision, self.id);
        self.completed = true;
    }
}

impl Drop for CheckoutGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.reporter
                .on_checkout_failed(self.url, self.revision, self.id);
        }
    }
}
