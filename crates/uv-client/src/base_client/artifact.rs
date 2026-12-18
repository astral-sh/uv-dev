//! Bind a listing credential to an artifact client without changing the
//! shared index client or its connection pools.

use std::borrow::Cow;

use http::Extensions;
use uv_auth::ArtifactGrant;
use uv_distribution_types::IndexUrl;
use uv_redacted::SafeUrl;
use uv_reqwest::{Request, Response};
use uv_reqwest_middleware::{ClientWithMiddleware, Middleware, Next};

use crate::{CachedClient, RegistryClient};

impl RegistryClient {
    /// Return a client for fetching the artifact selected from `index`.
    ///
    /// A redirected listing can supply credentials for its own artifacts.
    /// Exact-URL checks also apply to requests created by a range reader or
    /// resumed by a streaming download.
    pub fn artifact_client(
        &self,
        index: Option<&IndexUrl>,
        url: &SafeUrl,
    ) -> Cow<'_, CachedClient> {
        let client = self.cached_client();
        let base = client.uncached();
        let Some(grant) = base
            .credentials_cache()
            .artifact_grants()
            .and_then(|grants| grants.get(self.artifact_grant_source(index?)?, url))
        else {
            return Cow::Borrowed(client);
        };

        let mut scoped = base.clone();
        scoped.client = uv_reqwest_middleware::ClientBuilder::new(base.raw_client().clone())
            .with(ForArtifact {
                grant,
                inner: scoped.client,
            })
            .build();
        Cow::Owned(CachedClient::new(scoped))
    }
}

struct ForArtifact {
    grant: ArtifactGrant,
    inner: ClientWithMiddleware,
}

#[async_trait::async_trait]
impl Middleware for ForArtifact {
    async fn handle(
        &self,
        request: Request,
        extensions: &mut Extensions,
        _next: Next<'_>,
    ) -> uv_reqwest_middleware::Result<Response> {
        if self.grant.matches(&request) {
            let mut scope = self.grant.scope(extensions);
            return self
                .inner
                .execute_with_extensions(request, scope.extensions())
                .await;
        }
        self.inner
            .execute_with_extensions(request, extensions)
            .await
    }
}
