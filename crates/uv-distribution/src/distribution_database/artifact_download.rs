use std::borrow::Cow;

use serde::Serialize;
use serde::de::DeserializeOwned;
use uv_reqwest::Response;
use uv_reqwest::header::{ACCEPT_ENCODING, HeaderValue, IF_RANGE, RANGE};
use uv_reqwest_middleware::RequestBuilder;

use uv_cache::CacheEntry;
use uv_client::{CacheControl, CachedClient, CachedClientError, RetryState};
use uv_distribution_types::IndexUrl;
use uv_redacted::SafeUrl;

use super::ManagedClient;
use crate::Error;

/// Binds an archive URL to the client selected for its initiating index.
/// Cache misses, refreshes, and range requests all use that binding.
pub(crate) struct ArtifactDownload<'a> {
    url: &'a SafeUrl,
    client: Cow<'a, CachedClient>,
    managed: &'a ManagedClient<'a>,
}

#[derive(Clone, Copy)]
pub(crate) enum ArtifactCache {
    Allow,
    Bypass,
}

impl ManagedClient<'_> {
    /// Use the effective index and artifact URL after proxy routing. A direct URL
    /// has no initiating index, even if a registry advertised the same URL.
    pub(crate) fn artifact_download<'a>(
        &'a self,
        index: Option<&IndexUrl>,
        url: &'a SafeUrl,
    ) -> ArtifactDownload<'a> {
        ArtifactDownload {
            url,
            client: self.unmanaged.artifact_client(index, url),
            managed: self,
        }
    }
}

impl ArtifactDownload<'_> {
    pub(super) fn url(&self) -> &SafeUrl {
        self.url
    }

    fn request(&self) -> RequestBuilder {
        // Archive hashes and resume offsets refer to the bytes of the file.
        self.client
            .uncached()
            .get(self.url.clone())
            .header(ACCEPT_ENCODING, "identity")
    }

    pub(crate) async fn fetch<T>(
        &self,
        cache: ArtifactCache,
        entry: &CacheEntry,
        control: CacheControl,
        download: impl AsyncFn(Response, &mut RetryState) -> Result<T, Error>,
    ) -> Result<T, Error>
    where
        T: Serialize + DeserializeOwned + Send + 'static,
    {
        let request = self.request().build()?;
        let _permit = self.managed.permit().await;
        match cache {
            ArtifactCache::Allow => {
                self.client
                    .get_serde_with_retry(request, entry, control, download)
                    .await
            }
            ArtifactCache::Bypass => {
                self.client
                    .skip_cache_with_retry(request, entry, control, download)
                    .await
            }
        }
        .map_err(|err| match err {
            CachedClientError::Client(err) => Error::Client(err),
            CachedClientError::Callback { err, .. } => err,
        })
    }

    /// Called from inside the download callback, which holds the concurrency permit.
    pub(super) async fn resume(
        &self,
        offset: u64,
        strong_etag: &HeaderValue,
        retries: &mut RetryState,
    ) -> uv_reqwest_middleware::Result<Response> {
        let request = self
            .request()
            .header(RANGE, format!("bytes={offset}-"))
            .header(IF_RANGE, strong_etag);
        retries.send(request).await
    }
}
