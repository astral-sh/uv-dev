//! Detects ambient OIDC credentials in a variety of environments.
//!
//! # Supported Environments
//!
//! * GitHub Actions (with `id-token: write`)
//! * GitLab CI
//! * Buildkite
//! * `CircleCI`
//!
//! # Usage
//!
//! ```no_run
//! # async fn example() -> Result<(), uv_ambient_id::Error> {
//! let audience = "my-service";
//! let detector = uv_ambient_id::Detector::new();
//! match detector.detect(audience).await? {
//!     Some(_) => println!("Detected ID token"),
//!     None => println!("No ambient ID token detected"),
//! }
//! # Ok(())
//! # }
//! ```

#![deny(rustdoc::broken_intra_doc_links)]
#![deny(missing_docs)]
#![deny(unsafe_code)]

#[cfg(not(test))]
use std::env::var;
#[cfg(test)]
use tests::var;

use secrecy::{ExposeSecret, SecretString};
use uv_reqwest_middleware::ClientWithMiddleware;

mod buildkite;
mod circleci;
mod github;
mod gitlab;

pub use buildkite::Error as BuildkiteError;
pub use github::Error as GitHubError;
pub use gitlab::Error as GitLabError;

/// A detected ID token.
///
/// This is a newtype around a [`SecretString`] that ensures zero-on-drop
/// semantics for the token.
///
/// The only way to get the token's value is via [`reveal`](IdToken::reveal).
pub struct IdToken(SecretString);

impl IdToken {
    /// Reveals the detected ID token.
    ///
    /// This returns a reference to the inner token, which is a secret
    /// and must be handled with care.
    pub fn reveal(&self) -> &str {
        self.0.expose_secret()
    }
}

/// Errors that can occur during detection.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An error occurred while detecting GitHub Actions credentials.
    #[error("GitHub Actions detection error")]
    GitHubActions(#[from] GitHubError),
    /// An error occurred while detecting GitLab CI credentials.
    #[error("GitLab CI detection error")]
    GitLabCI(#[from] GitLabError),
    /// An error occurred while detecting Buildkite credentials.
    #[error("Buildkite detection error")]
    Buildkite(#[from] buildkite::Error),
    /// An error occurred while detecting `CircleCI` credentials.
    #[error("CircleCI detection error")]
    CircleCI(#[from] circleci::Error),
}

#[derive(Default)]
struct DetectionState {
    client: ClientWithMiddleware,
}

/// A trait for detecting ambient OIDC credentials.
trait DetectionStrategy {
    type Error;

    fn new(state: &DetectionState) -> Option<Self>
    where
        Self: Sized;

    async fn detect(&self, audience: &str) -> Result<IdToken, Self::Error>;
}

/// Detector for ambient OIDC credentials.
#[derive(Default)]
pub struct Detector {
    state: DetectionState,
}

impl Detector {
    /// Creates a new detector with default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a new detector with the given HTTP client middleware stack.
    pub fn new_with_client(client: impl Into<ClientWithMiddleware>) -> Self {
        Self {
            state: DetectionState {
                client: client.into(),
            },
        }
    }

    /// Detects ambient OIDC credentials in the current environment.
    ///
    /// The given `audience` controls the `aud` claim in the returned ID token.
    ///
    /// This function runs a series of detection strategies and returns
    /// the first successful one. If no credentials are found,
    /// it returns `Ok(None)`.
    ///
    /// If any (hard) errors occur during detection, it returns `Err`.
    pub async fn detect(&self, audience: &str) -> Result<Option<IdToken>, Error> {
        macro_rules! detect {
            ($detector:path) => {
                if let Some(detector) = <$detector>::new(&self.state) {
                    detector.detect(audience).await.map_err(Into::into).map(Some)
                } else {
                    Ok(None)
                }
            };
            ($detector:path, $($rest:path),+) => {
                if let Some(detector) = <$detector>::new(&self.state) {
                    detector.detect(audience).await.map_err(Into::into).map(Some)
                } else {
                    detect!($($rest),+)
                }
            };
        }

        detect!(
            github::GitHubActions,
            gitlab::GitLabCI,
            buildkite::Buildkite,
            circleci::CircleCI
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::env::VarError;

    use crate::Detector;

    // Each Tokio test uses a current-thread runtime. Override only the variables
    // under test so parallel tests never mutate the process environment.
    thread_local! {
        static OVERRIDES: RefCell<HashMap<&'static str, Option<String>>> = RefCell::default();
    }

    pub(crate) fn var(key: &str) -> Result<String, VarError> {
        OVERRIDES.with_borrow(|vars| match vars.get(key) {
            Some(value) => value.clone().ok_or(VarError::NotPresent),
            None => std::env::var(key),
        })
    }

    #[derive(Default)]
    pub(crate) struct EnvScope {
        keys: Vec<&'static str>,
    }

    impl EnvScope {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn setenv(&mut self, key: &'static str, value: &str) {
            self.keys.push(key);
            OVERRIDES.with_borrow_mut(|vars| vars.insert(key, Some(value.to_owned())));
        }

        pub(crate) fn unsetenv(&mut self, key: &'static str) {
            self.keys.push(key);
            OVERRIDES.with_borrow_mut(|vars| vars.insert(key, None));
        }
    }

    impl Drop for EnvScope {
        fn drop(&mut self) {
            OVERRIDES.with_borrow_mut(|vars| {
                for key in &self.keys {
                    vars.remove(key);
                }
            });
        }
    }

    #[tokio::test]
    async fn test_no_detection() {
        let mut scope = EnvScope::new();
        scope.unsetenv("GITHUB_ACTIONS");
        scope.unsetenv("GITLAB_CI");
        scope.unsetenv("BUILDKITE");
        scope.unsetenv("CIRCLECI");

        let detector = Detector::new();

        assert!(
            detector
                .detect("bupkis")
                .await
                .expect("should not error")
                .is_none()
        );
    }
}
