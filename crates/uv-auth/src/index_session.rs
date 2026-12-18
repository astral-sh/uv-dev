//! Challenge-only authentication for same-origin aliases of configured feeds.

use std::mem;
use std::sync::{Arc, Mutex, Weak};

use http::{Extensions, Method};
use uv_reqwest::Request;

use uv_redacted::SafeUrl;

use crate::credentials::Authentication;
use crate::{Credentials, Index, Indexes, RealmRef};

enum Eligibility {
    FirstHop,
    Delegated(Box<FeedAccount>),
    Revoked,
}

struct FeedAccount {
    index: Index,
    credentials: Credentials,
}

/// A named feed can redirect to a UUID-based path outside its index root.
/// A challenge from that alias may be answered with the same account if
/// every intermediate hop shares the origin and avoids other indexes and accounts.
pub struct IndexSession<'a> {
    indexes: &'a Indexes,
    eligibility: Eligibility,
}

impl<'a> IndexSession<'a> {
    /// Start a session for one redirect chain.
    pub fn new(indexes: &'a Indexes) -> Self {
        Self {
            indexes,
            eligibility: Eligibility::FirstHop,
        }
    }

    /// Within one origin, only inherit caller headers when both URLs have the same index scope.
    pub fn shares_credential_scope(&self, from: &SafeUrl, to: &SafeUrl) -> bool {
        self.indexes.index_for(from) == self.indexes.index_for(to)
    }

    /// Hold the returned guard while running middleware for this hop.
    pub fn prepare(
        &mut self,
        request: &Request,
        extensions: &mut Extensions,
    ) -> Option<SessionGuard<'_>> {
        extensions.remove::<Weak<IndexHop>>();
        let eligibility = mem::replace(&mut self.eligibility, Eligibility::Revoked);
        let url = SafeUrl::ref_cast(request.url());
        match &eligibility {
            Eligibility::Revoked => return None,
            Eligibility::FirstHop => {
                if request.redirect_count() > 0 || self.indexes.index_for(url).is_none() {
                    return None;
                }
            }
            Eligibility::Delegated(feed) => {
                if RealmRef::from(url) != RealmRef::from(&feed.index.url)
                    || self
                        .indexes
                        .index_for(url)
                        .is_some_and(|index| index != &feed.index)
                    || request.location_authorization().is_some()
                {
                    return None;
                }
            }
        }
        let hop = Arc::new(IndexHop {
            state: Mutex::new(eligibility),
            destination: blake3::hash(url.as_str().as_bytes()),
            number: request.redirect_count(),
            method: request.method().clone(),
        });
        extensions.insert(Arc::downgrade(&hop));
        Some(SessionGuard {
            next: &mut self.eligibility,
            hop,
        })
    }
}

/// On return or cancellation, retire this hop's access before transferring
/// its final state to the session. Copies of its extensions confer no authority.
pub struct SessionGuard<'a> {
    next: &'a mut Eligibility,
    hop: Arc<IndexHop>,
}

impl Drop for SessionGuard<'_> {
    fn drop(&mut self) {
        let mut state = match self.hop.state.lock() {
            Ok(state) => state,
            Err(error) => {
                *error.into_inner() = Eligibility::Revoked;
                return;
            }
        };
        if let Eligibility::Delegated(feed) = mem::replace(&mut *state, Eligibility::Revoked) {
            *self.next = Eligibility::Delegated(feed);
        }
    }
}

pub(crate) struct IndexHop {
    destination: blake3::Hash,
    number: usize,
    method: Method,
    state: Mutex<Eligibility>,
}

impl IndexHop {
    pub(crate) fn for_request(extensions: &Extensions, request: &Request) -> Option<Arc<Self>> {
        let hop = extensions.get::<Weak<Self>>()?.upgrade()?;
        if hop.number != request.redirect_count()
            || hop.method != *request.method()
            || hop.destination != blake3::hash(request.url().as_str().as_bytes())
        {
            // Middleware retargeted this request or reused its extensions.
            *hop.state.lock().unwrap() = Eligibility::Revoked;
            return None;
        }
        Some(hop)
    }

    /// Record the account that actually obtained a redirect.
    pub(crate) fn record(&self, index: Option<&Index>, authentication: &Authentication) {
        let mut state = self.state.lock().unwrap();
        // Cloud signers must remain within their configured endpoint path.
        let Authentication::Credentials(credentials) = authentication else {
            *state = Eligibility::Revoked;
            return;
        };
        match &*state {
            Eligibility::FirstHop => {
                if let Some(index) = index
                    && authentication.is_authenticated()
                {
                    *state = Eligibility::Delegated(Box::new(FeedAccount {
                        index: index.clone(),
                        credentials: credentials.clone(),
                    }));
                } else {
                    *state = Eligibility::Revoked;
                }
            }
            Eligibility::Delegated(feed) => {
                if &feed.credentials != credentials {
                    *state = Eligibility::Revoked;
                }
            }
            Eligibility::Revoked => {}
        }
    }

    pub(crate) fn after_challenge(&self) -> Option<Credentials> {
        if self.number > 0
            && let Eligibility::Delegated(feed) = &*self.state.lock().unwrap()
        {
            return Some(feed.credentials.clone());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use uv_redacted::SafeUrlError;

    use super::*;
    use crate::AuthPolicy;

    #[test]
    fn retained_extension_cannot_reactivate_retired_hop() -> Result<(), SafeUrlError> {
        let url = SafeUrl::parse("https://example.com/simple/")?;
        let index = Index {
            root_url: url.clone(),
            url: url.clone(),
            auth_policy: AuthPolicy::Auto,
        };
        let indexes = Indexes::from_indexes([index.clone()]);
        let mut session = IndexSession::new(&indexes);
        let mut request = Request::new(Method::GET, url.into_unsafe_url());
        let mut extensions = Extensions::new();
        let guard = session
            .prepare(&request, &mut extensions)
            .expect("configured index");
        let retained =
            IndexHop::for_request(&extensions.clone(), &request).expect("matching request");
        let credentials = Authentication::from(Credentials::basic(
            Some("feed".into()),
            Some("token".into()),
        ));
        retained.record(Some(&index), &credentials);

        // Copied extensions can't authorize another method at the same URL.
        *request.method_mut() = Method::POST;
        assert!(IndexHop::for_request(&extensions, &request).is_none());
        drop(guard);

        retained.record(Some(&index), &credentials);
        assert!(matches!(
            *retained.state.lock().unwrap(),
            Eligibility::Revoked
        ));
        assert!(session.prepare(&request, &mut extensions).is_none());
        Ok(())
    }
}
