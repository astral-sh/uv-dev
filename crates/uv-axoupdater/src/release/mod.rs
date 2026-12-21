use std::fmt;

use serde::Deserialize;

use crate::{
    AxoUpdater, UpdateRequest, Version,
    errors::{AxoupdateError, AxoupdateResult},
};

#[cfg(feature = "github_releases")]
pub(crate) mod github;

/// A struct representing a specific release, either from GitHub or Axo Releases.
#[derive(Clone, Debug)]
pub struct Release {
    /// The tag this release represents
    pub tag_name: String,
    /// The version this release represents
    pub version: Version,
    /// The name of the release
    pub name: String,
    /// The URL at which this release lists
    pub url: String,
    /// All assets associated with this release
    pub assets: Vec<Asset>,
    /// Whether or not this release is a prerelease
    pub prerelease: bool,
}

/// Represents a specific asset inside a release.
#[derive(Clone, Debug)]
pub struct Asset {
    /// The URL at which this asset can be found
    pub url: String,
    /// The URL at which this asset can be downloaded
    pub browser_download_url: String,
    /// This asset's name
    pub name: String,
}

/// Where service this app's releases are hosted on
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseSourceType {
    /// GitHub Releases
    GitHub,
    /// Axo Releases
    Axo,
}

impl fmt::Display for ReleaseSourceType {
    /// Returns a string representation of this `ReleaseSourceType`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::GitHub => write!(f, "github"),
            Self::Axo => write!(f, "axodotdev"),
        }
    }
}

/// Information about the source of this app's releases
#[derive(Clone, Debug, Deserialize)]
pub struct ReleaseSource {
    /// Which hosting service to query for new releases
    pub release_type: ReleaseSourceType,
    /// Owner, in GitHub name-with-owner format
    pub owner: String,
    /// Name, in GitHub name-with-owner format
    pub name: String,
    /// The app's name; this can be distinct from the repository name above
    pub app_name: String,
}

impl AxoUpdater {
    /// Configures `AxoUpdater` to use a specific GitHub token when performing requests.
    /// This is useful in circumstances where the user may encounter rate
    /// limits, and is necessary to access private repositories.
    /// This must have the `repo` scope enabled.
    pub fn set_github_token(&mut self, token: &str) -> &mut Self {
        self.tokens.github = Some(token.to_owned());

        self
    }

    /// Configures `AxoUpdater` to use a specific Axo Releases token when performing requests.
    pub fn set_axo_token(&mut self, token: &str) -> &mut Self {
        self.tokens.axodotdev = Some(token.to_owned());

        self
    }

    pub(crate) async fn fetch_release(&mut self) -> AxoupdateResult<()> {
        let Some(app_name) = &self.name else {
            return Err(AxoupdateError::NotConfigured {
                missing_field: "app_name".to_owned(),
            });
        };
        let Some(source) = &self.source else {
            return Err(AxoupdateError::NotConfigured {
                missing_field: "source".to_owned(),
            });
        };

        let Some(release) = self.get_release(source).await? else {
            return Err(AxoupdateError::NoStableReleases {
                app_name: app_name.to_owned(),
            });
        };

        self.requested_release = Some(release);
        Ok(())
    }

    #[cfg_attr(
        not(feature = "github_releases"),
        expect(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "Only the GitHub backend performs asynchronous requests"
        )
    )]
    async fn get_release(&self, source: &ReleaseSource) -> AxoupdateResult<Option<Release>> {
        #[cfg(feature = "github_releases")]
        if source.release_type == ReleaseSourceType::GitHub {
            return github::get_release(
                source,
                &self.version_specifier,
                &self.client,
                self.tokens.github.as_deref(),
            )
            .await;
        }

        // Invalid version requests take precedence over backend errors.
        if let UpdateRequest::SpecificVersion(version) = &self.version_specifier {
            version.parse::<Version>()?;
        }
        Err(AxoupdateError::BackendDisabled {
            backend: source.release_type.to_string(),
        })
    }
}
