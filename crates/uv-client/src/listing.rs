use std::borrow::Cow;

use rkyv::util::AlignedVec;
use uv_auth::{AdvertisedArtifacts, AuthenticatedListing};
use uv_distribution_types::{FileLocation, IndexUrl};
use uv_redacted::SafeUrl;
use uv_reqwest::Response;

use crate::cached_client::Cacheable;
use crate::{Error, RegistryClient};

/// Only the parsed listing is serialized. Grants remain local to the result of
/// a live fetch and expire with it if the caller cancels or caching fails.
pub(crate) struct ParsedListing<T> {
    pub(crate) detail: T,
    pub(crate) grants: Option<Box<ListingGrants>>,
}

impl<T: Cacheable<Target = T> + Send + 'static> Cacheable for ParsedListing<T> {
    type Target = Self;

    fn from_aligned_bytes(bytes: AlignedVec) -> Result<Self, Error> {
        Ok(Self {
            detail: T::from_aligned_bytes(bytes)?,
            grants: None,
        })
    }

    fn to_bytes(&self) -> Result<Cow<'_, [u8]>, Error> {
        self.detail.to_bytes()
    }

    fn into_target(self) -> Self {
        self
    }
}

impl<T> ParsedListing<T> {
    pub(crate) fn publish(self, client: &RegistryClient) -> T {
        if let Some(grants) = self.grants {
            client
                .uncached_client()
                .credentials_cache()
                .publish_artifacts(grants.0);
        }
        self.detail
    }
}

/// The listing and initiating index that can authorize subsequent artifact requests.
pub(crate) struct ListingGrants(AdvertisedArtifacts);

impl ListingGrants {
    pub(crate) fn from_response(
        client: &RegistryClient,
        index: &IndexUrl,
        response: &Response,
    ) -> Option<Box<Self>> {
        let listing = AuthenticatedListing::from_response(response)?;
        // A listing can grant access only for the identity that fetched it.
        if client.artifact_grant_source(index)? != index.url() {
            return None;
        }
        Some(Box::new(Self(listing.artifacts(index.url()))))
    }

    pub(crate) fn advertise(&mut self, location: &FileLocation, has_sidecar: bool) {
        if let Ok(url) = location.to_url() {
            if has_sidecar {
                self.0.advertise(&sidecar_url(url.clone()));
            }
            self.0.advertise(&url);
        }
    }
}

/// PEP 658 appends `.metadata` to the path, leaving the query unchanged.
pub(crate) fn sidecar_url(mut url: SafeUrl) -> SafeUrl {
    let path = format!("{}.metadata", url.path());
    url.set_path(&path);
    url
}
