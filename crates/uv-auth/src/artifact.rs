//! A listing may supply a download token in a redirect. Authority to use
//! that token extends only to artifacts it advertises at the same origin.
//! These grants live in memory and never participate in index resolution.

use std::fmt;
use std::sync::{Arc, RwLock, Weak};

use http::{Extensions, HeaderValue, Method, StatusCode, header::AUTHORIZATION};
use rustc_hash::FxHashMap;
use uv_redacted::SafeUrl;
use uv_reqwest::{Request, Response};

use crate::{Credentials, CredentialsCache, Realm, RealmRef};

/// A server-supplied credential used to fetch a listing.
#[derive(Clone)]
pub struct AuthenticatedListing {
    origin: Realm,
    authorization: HeaderValue,
}

impl AuthenticatedListing {
    /// Capture the server-supplied header at dispatch, after middleware has
    /// applied destination policy. Local passwords and signers don't qualify.
    pub fn for_request(request: &Request) -> Option<Self> {
        let authorization = request.location_authorization()?.clone();
        Credentials::from_request(request).ok()??.password()?;
        Some(Self {
            authorization,
            origin: Realm::from(SafeUrl::ref_cast(request.url())),
        })
    }

    /// Make the credential available for listing parses and cache revalidation.
    pub fn attach(self, response: &mut Response) {
        if response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED {
            response.extensions_mut().insert(self);
        }
    }

    /// Retrieve the credential from a listing or revalidation response, if present.
    pub fn from_response(response: &Response) -> Option<Self> {
        response.extensions().get::<Self>().cloned()
    }

    /// Start collecting links advertised by this listing.
    pub fn artifacts(self, index: &SafeUrl) -> AdvertisedArtifacts {
        AdvertisedArtifacts {
            listing: self,
            index: source_key(index),
            targets: Vec::new(),
        }
    }
}

/// Unpublished artifact grants. An offloaded parser with this value has
/// no access to the credential cache, even if its caller is cancelled.
#[must_use]
pub struct AdvertisedArtifacts {
    listing: AuthenticatedListing,
    index: blake3::Hash,
    targets: Vec<blake3::Hash>,
}

impl AdvertisedArtifacts {
    /// Include a link only if it is on the listing's origin.
    pub fn advertise(&mut self, artifact: &SafeUrl) {
        if RealmRef::from(artifact) == RealmRef::from(&self.listing.origin) {
            self.targets.push(target_key(artifact));
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
struct ArtifactKey {
    index: blake3::Hash,
    target: blake3::Hash,
}

// Include the source's account when it is part of the URL.
fn source_key(index: &SafeUrl) -> blake3::Hash {
    blake3::hash(index.as_str().as_bytes())
}

// A signature binds the query, but fragments are local to the client.
fn target_key(url: &SafeUrl) -> blake3::Hash {
    let url = url.without_credentials();
    let url = url.as_str();
    let without_fragment = url.split_once('#').map_or(url, |(target, _)| target);
    blake3::hash(without_fragment.as_bytes())
}

/// In-memory artifact grants advertised by index listings.
#[derive(Default)]
pub struct ArtifactGrants(RwLock<FxHashMap<ArtifactKey, HeaderValue>>);

impl fmt::Debug for ArtifactGrants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Even source digests could be used to verify a guess at an index password.
        f.debug_struct("ArtifactGrants").finish_non_exhaustive()
    }
}

impl CredentialsCache {
    /// Publish the links from a successfully parsed listing together.
    pub fn publish_artifacts(&self, batch: AdvertisedArtifacts) {
        if batch.targets.is_empty() {
            return;
        }
        let mut grants = self
            .artifacts
            .get_or_init(ArtifactGrants::default)
            .0
            .write()
            .unwrap();
        for target in batch.targets {
            grants.insert(
                ArtifactKey {
                    index: batch.index,
                    target,
                },
                batch.listing.authorization.clone(),
            );
        }
    }

    /// Return the grant store if this command has received a listing credential.
    pub fn artifact_grants(&self) -> Option<&ArtifactGrants> {
        self.artifacts.get()
    }
}

impl ArtifactGrants {
    /// Look up a grant when fetching an artifact selected from this index.
    pub fn get(&self, index: &SafeUrl, artifact: &SafeUrl) -> Option<ArtifactGrant> {
        let key = ArtifactKey {
            index: source_key(index),
            target: target_key(artifact),
        };
        Some(ArtifactGrant {
            target: key.target,
            authorization: self.0.read().unwrap().get(&key)?.clone(),
        })
    }
}

/// Fallback authorization for one advertised artifact.
#[derive(Clone)]
pub struct ArtifactGrant {
    target: blake3::Hash,
    authorization: HeaderValue,
}

impl ArtifactGrant {
    /// Whether the grant applies to this exact artifact request.
    pub fn matches(&self, request: &Request) -> bool {
        request.redirect_count() == 0
            && matches!(*request.method(), Method::GET | Method::HEAD)
            && target_key(SafeUrl::ref_cast(request.url())) == self.target
    }

    /// Lend the grant to authentication middleware during one execution.
    pub fn scope<'a>(&self, extensions: &'a mut Extensions) -> GrantScope<'a> {
        let grant = Arc::new(self.clone());
        let previous = extensions.insert(ActiveGrant(Arc::downgrade(&grant)));
        GrantScope {
            extensions,
            previous,
            _grant: grant,
        }
    }

    /// Only used after an anonymous challenge and destination credential lookup.
    pub(crate) fn apply(extensions: &Extensions, request: &mut Request) -> bool {
        let Some(grant) = extensions
            .get::<ActiveGrant>()
            .and_then(|active| active.0.upgrade())
        else {
            return false;
        };
        if request.headers().contains_key(AUTHORIZATION) || !grant.matches(request) {
            return false;
        }
        request
            .headers_mut()
            .insert(AUTHORIZATION, grant.authorization.clone());
        true
    }
}

#[derive(Clone)]
struct ActiveGrant(Weak<ArtifactGrant>);

/// Restores the caller's extensions even on cancellation. Clones of the
/// extensions retain only a weak reference that expires with this scope.
pub struct GrantScope<'a> {
    extensions: &'a mut Extensions,
    previous: Option<ActiveGrant>,
    _grant: Arc<ArtifactGrant>,
}

impl GrantScope<'_> {
    /// Middleware context for the artifact execution.
    pub fn extensions(&mut self) -> &mut Extensions {
        self.extensions
    }
}

impl Drop for GrantScope<'_> {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            self.extensions.insert(previous);
        } else {
            self.extensions.remove::<ActiveGrant>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_requires_publication_and_expires_with_its_scope() -> anyhow::Result<()> {
        let source = SafeUrl::parse("https://index.example/simple")?;
        let artifact = SafeUrl::parse("https://files.example/wheel?sig=read")?;
        let other_query = SafeUrl::parse("https://files.example/wheel?sig=other")?;
        let other_origin = SafeUrl::parse("https://other.example/wheel?sig=read")?;
        let cache = CredentialsCache::new();
        let mut token = HeaderValue::from_static("Basic OnRva2Vu");
        token.set_sensitive(true);
        let mut batch = AuthenticatedListing {
            origin: Realm::from(&artifact),
            authorization: token,
        }
        .artifacts(&source);
        batch.advertise(&artifact);
        batch.advertise(&other_origin);
        assert!(cache.artifact_grants().is_none());
        cache.publish_artifacts(batch);

        let grants = cache.artifact_grants().expect("published");
        assert!(grants.get(&artifact, &artifact).is_none());
        assert!(grants.get(&source, &other_query).is_none());
        assert!(grants.get(&source, &other_origin).is_none());
        let grant = grants.get(&source, &artifact).expect("listed artifact");
        let request = || Request::new(Method::GET, artifact.clone().into_unsafe_url());

        let mut extensions = Extensions::new();
        let mut scope = grant.scope(&mut extensions);
        let saved = scope.extensions().clone();
        let mut authorized = request();
        assert!(ArtifactGrant::apply(&saved, &mut authorized));
        assert!(authorized.headers()[AUTHORIZATION].is_sensitive());

        drop(scope);
        assert!(!ArtifactGrant::apply(&saved, &mut request()));
        assert!(!ArtifactGrant::apply(&extensions, &mut request()));
        Ok(())
    }
}
