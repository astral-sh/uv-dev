use std::fmt;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, OnceLock};
use std::sync::{Mutex, RwLock};

use http::header::AUTHORIZATION;
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHasher};
use tokio::sync::OnceCell;
use tracing::trace;
use uv_reqwest::Request;

use uv_redacted::SafeUrl;

use crate::artifact::ArtifactGrants;
use crate::credentials::{Authentication, CredentialsFromUrlError, Username};
use crate::{Credentials, Index, Realm};

pub(crate) type ProviderLookup = Arc<OnceCell<Option<Arc<Authentication>>>>;
type ProviderLookups =
    papaya::HashMap<(FetchUrl, Username), ProviderLookup, BuildHasherDefault<FxHasher>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FetchUrl {
    /// A full index URL
    Index(SafeUrl),
    /// A realm URL
    Realm(Realm),
}

#[derive(Debug)] // All internal types are redacted.
pub struct CredentialsCache {
    pub(crate) artifacts: OnceLock<ArtifactGrants>,
    /// A cache tracking the result of realm or index URL fetches from external services
    fetches: ProviderLookups,

    /// A cache per realm and username
    realms: RwLock<FxHashMap<(Realm, Username), Arc<Authentication>>>,
    /// A cache per URL, uses a trie for efficient prefix queries.
    urls: RwLock<UrlTrie<Arc<Authentication>>>,
}

impl Default for CredentialsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CredentialsCache {
    /// Create a new cache.
    pub fn new() -> Self {
        Self {
            fetches: ProviderLookups::default(),
            artifacts: OnceLock::new(),
            realms: RwLock::new(FxHashMap::default()),
            urls: RwLock::new(UrlTrie::new()),
        }
    }

    /// Populate the global authentication store with credentials on a URL, if there are any.
    ///
    /// Returns `true` if the store was updated.
    pub fn store_credentials_from_url(
        &self,
        url: &SafeUrl,
    ) -> Result<bool, CredentialsFromUrlError> {
        if let Some(credentials) = Credentials::from_url(url)? {
            trace!("Caching credentials for `{url}`");
            self.insert(url, Arc::new(Authentication::from(credentials)));
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Populate the global authentication store with credentials on a URL, if there are any.
    ///
    /// Returns `true` if the store was updated.
    pub fn store_credentials(&self, url: &SafeUrl, credentials: Credentials) {
        trace!("Caching credentials for `{url}`");
        self.insert(url, Arc::new(Authentication::from(credentials)));
    }
}

impl RequestCache<'_> {
    /// Return the credentials that should be used for a realm and username, if any.
    pub(crate) fn get_realm(
        &self,
        realm: Realm,
        username: Username,
    ) -> Option<Arc<Authentication>> {
        // The redirecting server chooses the destination path. A sibling
        // index on the same host may have its own credentials.
        let Scope::Direct(cache) = self.scope else {
            return None;
        };
        let realms = cache.realms.read().unwrap();
        let given_username = username.is_some();
        let key = (realm, username);
        let realm_username = fmt::from_fn(|f| {
            let (realm, username) = &key;
            if let Some(username) = username.as_deref() {
                write!(f, "{username}@{realm}")
            } else {
                write!(f, "{realm}")
            }
        });

        let Some(credentials) = realms.get(&key).cloned() else {
            trace!("No credentials in cache for realm {realm_username}");
            return None;
        };

        if given_username && credentials.password().is_none() {
            // If given a username, don't return password-less credentials
            trace!("No password in cache for realm {realm_username}");
            return None;
        }

        trace!("Found cached credentials for realm {realm_username}");
        Some(credentials)
    }

    /// Return the cached credentials for a URL and username, if any.
    ///
    /// Note we do not cache per username, but if a username is passed we will confirm that the
    /// cached credentials have a username equal to the provided one — otherwise `None` is returned.
    /// Direct requests can query the realm cache for another account.
    pub(crate) fn get_url(
        &self,
        url: &SafeUrl,
        username: &Username,
    ) -> Option<Arc<Authentication>> {
        let urls = self.urls.read().unwrap();
        let credentials = urls.get_within(url, self.min_path_len);
        if let Some(credentials) = credentials {
            if username.is_none() || username.as_deref() == credentials.username() {
                if username.is_some() && credentials.password().is_none() {
                    // If given a username, don't return password-less credentials
                    trace!("No password in URL cache");
                    return None;
                }
                trace!("Found matching credentials in URL cache");
                return Some(credentials.clone());
            }
        }
        trace!("No matching credentials in URL cache");
        None
    }
}

impl CredentialsCache {
    /// Update the cache with the given credentials.
    pub(crate) fn insert(&self, url: &SafeUrl, credentials: Arc<Authentication>) {
        // Do not cache empty credentials
        if credentials.is_empty() {
            return;
        }

        // Insert an entry for requests including the username
        let username = credentials.to_username();
        if username.is_some() {
            let realm = (Realm::from(url), username);
            self.insert_realm(realm, &credentials);
        }

        // Insert an entry for requests with no username
        self.insert_realm((Realm::from(url), Username::none()), &credentials);

        // Insert an entry for the URL
        let mut urls = self.urls.write().unwrap();
        urls.insert(url, credentials);
    }

    /// Private interface to update a realm cache entry.
    ///
    /// Returns replaced credentials, if any.
    fn insert_realm(
        &self,
        key: (Realm, Username),
        credentials: &Arc<Authentication>,
    ) -> Option<Arc<Authentication>> {
        // Do not cache empty credentials
        if credentials.is_empty() {
            return None;
        }

        let mut realms = self.realms.write().unwrap();

        // Always replace existing entries if we have a password or token
        if credentials.is_authenticated() {
            return realms.insert(key, credentials.clone());
        }

        // If we only have a username, add a new entry or replace an existing entry if it doesn't have a password
        let existing = realms.get(&key);
        if existing.is_none_or(|credentials| credentials.password().is_none()) {
            return realms.insert(key, credentials.clone());
        }

        None
    }
}

/// Keep anonymous redirect lookups local to one middleware configuration.
/// This lets requests to the same CDN reuse a provider result without
/// initializing a realm-wide entry used by independent index requests.
#[derive(Default)]
pub(crate) struct AuthCache {
    pub(crate) shared: Arc<CredentialsCache>,
    anonymous_redirects: AnonymousLookups,
}

impl AuthCache {
    pub(crate) fn for_request(&self, request: &Request, index: Option<&Index>) -> RequestCache<'_> {
        let scope = if request.redirect_count() == 0 {
            Scope::Direct(&self.shared)
        } else if request.headers().contains_key(AUTHORIZATION) {
            Scope::AuthorizedRedirect
        } else {
            Scope::AnonymousRedirect(&self.anonymous_redirects)
        };
        RequestCache {
            min_path_len: match scope {
                Scope::Direct(_) => 0,
                Scope::AnonymousRedirect(_) | Scope::AuthorizedRedirect => {
                    index.map_or(0, |index| index.root_url.path().len())
                }
            },
            urls: &self.shared.urls,
            scope,
        }
    }
}

pub(crate) struct RequestCache<'a> {
    /// Exclude credentials from ancestors outside the destination index.
    min_path_len: usize,
    urls: &'a RwLock<UrlTrie<Arc<Authentication>>>,
    scope: Scope<'a>,
}

/// Only a direct request may update the account or realm used for later
/// requests. A redirect can use matching URL credentials for its own hop.
enum Scope<'a> {
    Direct(&'a CredentialsCache),
    AnonymousRedirect(&'a AnonymousLookups),
    AuthorizedRedirect,
}

impl RequestCache<'_> {
    pub(crate) fn remember(&self, url: &SafeUrl, credentials: Arc<Authentication>) {
        if let Scope::Direct(cache) = self.scope {
            trace!("Updating cached credentials for `{url}` to {credentials:?}");
            cache.insert(url, credentials);
        }
    }

    pub(crate) fn provider_lookup(
        &self,
        url: &SafeUrl,
        index: Option<&SafeUrl>,
        username: Username,
    ) -> ProviderLookup {
        match self.scope {
            Scope::AuthorizedRedirect => ProviderLookup::default(),
            Scope::AnonymousRedirect(cache) => cache.lookup(url, &username),
            Scope::Direct(cache) => {
                let scope = if let Some(index) = index {
                    FetchUrl::Index(index.clone())
                } else {
                    FetchUrl::Realm(Realm::from(url))
                };
                Arc::clone(
                    cache
                        .fetches
                        .pin()
                        .get_or_insert_with((scope, username), ProviderLookup::default),
                )
            }
        }
    }
}

#[derive(Eq, PartialEq, Hash)]
struct AnonymousKey {
    destination: blake3::Hash,
    username: Option<blake3::Hash>,
}

#[derive(Default)]
struct AnonymousLookups(Mutex<IndexMap<AnonymousKey, ProviderLookup>>);

impl AnonymousLookups {
    fn lookup(&self, url: &SafeUrl, username: &Username) -> ProviderLookup {
        // Signed URLs can be both sensitive and different for every request.
        // Keep fixed-size digests and evict the oldest entry at the limit.
        const MAX_DESTINATIONS: usize = 128;
        let key = AnonymousKey {
            destination: blake3::hash(url.as_str().as_bytes()),
            username: username
                .as_deref()
                .map(|username| blake3::hash(username.as_bytes())),
        };
        let mut entries = self.0.lock().unwrap();
        let lookup = Arc::clone(entries.entry(key).or_default());
        if entries.len() > MAX_DESTINATIONS {
            entries.shift_remove_index(0);
        }
        lookup
    }
}

#[derive(Debug)]
struct UrlTrie<T> {
    states: Vec<TrieState<T>>,
}

#[derive(Debug)]
struct TrieState<T> {
    children: Vec<(String, usize)>,
    value: Option<T>,
}

impl<T> Default for TrieState<T> {
    fn default() -> Self {
        Self {
            children: vec![],
            value: None,
        }
    }
}

impl<T> UrlTrie<T> {
    fn new() -> Self {
        let mut trie = Self { states: vec![] };
        trie.alloc();
        trie
    }

    #[cfg(test)]
    fn get(&self, url: &SafeUrl) -> Option<&T> {
        self.get_within(url, 0)
    }

    /// Return the longest matching path prefix within the destination scope.
    fn get_within(&self, url: &SafeUrl, min_path_len: usize) -> Option<&T> {
        let realm = Realm::from(url).to_string();
        let components = path_components(url)?;
        let mut state = self.states[0].get(&realm)?;
        let mut path_len = 0;
        let mut longest_match = None;
        for component in components {
            path_len += component.len();
            let Some(next) = self.states[state].get(component) else {
                break;
            };
            state = next;
            if path_len >= min_path_len
                && let Some(value) = &self.states[state].value
            {
                longest_match = Some(value);
            }
        }
        longest_match
    }

    fn insert(&mut self, url: &SafeUrl, value: T) {
        // Opaque URLs have no path hierarchy for prefix matching.
        let realm = Realm::from(url).to_string();
        let Some(components) = path_components(url) else {
            return;
        };
        let mut state = 0;
        for component in std::iter::once(realm.as_str()).chain(components) {
            match self.states[state].index(component) {
                Ok(i) => state = self.states[state].children[i].1,
                Err(i) => {
                    let new_state = self.alloc();
                    self.states[state]
                        .children
                        .insert(i, (component.to_string(), new_state));
                    state = new_state;
                }
            }
        }
        self.states[state].value = Some(value);
    }

    fn alloc(&mut self) -> usize {
        let id = self.states.len();
        self.states.push(TrieState::default());
        id
    }
}

/// Store separators as edges so URL credential scopes follow the same prefix
/// rule as indexes. For example, `/team/` covers `/team/file` but excludes
/// `/team` itself, and `/team//private` is distinct from `/team/private`.
fn path_components(url: &SafeUrl) -> Option<impl Iterator<Item = &str>> {
    Some(
        url.path_segments()?.flat_map(|segment| {
            std::iter::once("/").chain((!segment.is_empty()).then_some(segment))
        }),
    )
}

impl<T> TrieState<T> {
    fn get(&self, component: &str) -> Option<usize> {
        let i = self.index(component).ok()?;
        Some(self.children[i].1)
    }

    fn index(&self, component: &str) -> Result<usize, usize> {
        self.children
            .binary_search_by(|(label, _)| label.as_str().cmp(component))
    }
}

#[cfg(test)]
mod tests {
    use uv_redacted::SafeUrlError;

    use crate::Credentials;
    use crate::credentials::Password;
    use crate::index::is_path_prefix;

    use super::*;

    #[test]
    fn test_trie() {
        let credentials1 =
            Credentials::basic(Some("username1".to_string()), Some("password1".to_string()));
        let credentials2 =
            Credentials::basic(Some("username2".to_string()), Some("password2".to_string()));
        let credentials3 =
            Credentials::basic(Some("username3".to_string()), Some("password3".to_string()));
        let credentials4 =
            Credentials::basic(Some("username4".to_string()), Some("password4".to_string()));

        let mut trie = UrlTrie::new();
        trie.insert(
            &SafeUrl::parse("https://burntsushi.net").unwrap(),
            credentials1.clone(),
        );
        trie.insert(
            &SafeUrl::parse("https://astral.sh").unwrap(),
            credentials2.clone(),
        );
        trie.insert(
            &SafeUrl::parse("https://example.com/foo").unwrap(),
            credentials3.clone(),
        );
        trie.insert(
            &SafeUrl::parse("https://example.com/bar").unwrap(),
            credentials4.clone(),
        );

        let url = SafeUrl::parse("https://burntsushi.net/regex-internals").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials1));

        let url = SafeUrl::parse("https://burntsushi.net/").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials1));

        let url = SafeUrl::parse("https://astral.sh/about").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials2));

        let url = SafeUrl::parse("https://example.com/foo").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials3));

        let url = SafeUrl::parse("https://example.com/foo/").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials3));

        let url = SafeUrl::parse("https://example.com/foo/bar").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials3));

        let url = SafeUrl::parse("https://example.com/bar").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials4));

        let url = SafeUrl::parse("https://example.com/bar/").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials4));

        let url = SafeUrl::parse("https://example.com/bar/foo").unwrap();
        assert_eq!(trie.get(&url), Some(&credentials4));

        let url = SafeUrl::parse("https://example.com/about").unwrap();
        assert_eq!(trie.get(&url), None);

        let url = SafeUrl::parse("https://example.com/foobar").unwrap();
        assert_eq!(trie.get(&url), None);
    }

    #[test]
    fn credential_scopes_agree_with_index_paths() -> Result<(), SafeUrlError> {
        let paths = [
            "/",
            "//",
            "/team",
            "/teams",
            "/team/",
            "/team//",
            "/team/private",
            "/team//private",
            "/team/private/file",
            "/team//private/file",
            "/team%2Fprivate",
        ];
        for prefix in paths {
            let mut trie = UrlTrie::new();
            trie.insert(
                &SafeUrl::parse(&format!("https://example.com{prefix}"))?,
                (),
            );
            for path in paths {
                let url = SafeUrl::parse(&format!("https://example.com{path}"))?;
                assert_eq!(
                    trie.get(&url).is_some(),
                    is_path_prefix(prefix, path),
                    "{prefix} against {path}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn test_trie_longest_prefix() -> Result<(), SafeUrlError> {
        let parent = SafeUrl::parse("https://example.com/team")?;
        let child = SafeUrl::parse("https://example.com/team/private/simple")?;
        let parent_credentials =
            Credentials::basic(Some("team".to_string()), Some("password1".to_string()));
        let child_credentials =
            Credentials::basic(Some("private".to_string()), Some("password2".to_string()));

        let mut trie = UrlTrie::new();
        trie.insert(&parent, parent_credentials.clone());
        trie.insert(&child, child_credentials.clone());

        assert_eq!(trie.get(&child), Some(&child_credentials));

        let url = SafeUrl::parse("https://example.com/team/private/simple/anyio")?;
        assert_eq!(trie.get(&url), Some(&child_credentials));

        let url = SafeUrl::parse("https://example.com/team/private/files")?;
        assert_eq!(trie.get(&url), Some(&parent_credentials));

        Ok(())
    }

    #[test]
    fn test_trie_opaque_url() -> Result<(), SafeUrlError> {
        let mut trie = UrlTrie::new();
        let url = SafeUrl::parse("git+https:foo")?;
        let credentials =
            Credentials::basic(Some("username".to_string()), Some("password".to_string()));

        assert_eq!(trie.get(&url), None);
        trie.insert(&url, credentials.clone());
        assert_eq!(trie.get(&url), None);

        // Opaque URLs must not share credentials with hierarchical URLs in the same realm.
        let base_url = SafeUrl::parse("git+https:/")?;
        assert_eq!(trie.get(&base_url), None);
        trie.insert(&base_url, credentials.clone());
        assert_eq!(trie.get(&url), None);
        assert_eq!(trie.get(&base_url), Some(&credentials));

        Ok(())
    }

    #[test]
    fn only_direct_requests_populate_the_shared_cache() -> Result<(), SafeUrlError> {
        let cache = AuthCache::default();
        let url = SafeUrl::parse("https://files.example/archive")?;
        let credentials = Arc::new(Authentication::from(Credentials::basic(
            Some("reader".into()),
            Some("token".into()),
        )));
        let request = Request::new(http::Method::GET, url.clone().into_unsafe_url());
        let direct = cache.for_request(&request, None);

        for scope in [
            Scope::AnonymousRedirect(&cache.anonymous_redirects),
            Scope::AuthorizedRedirect,
        ] {
            let redirected = RequestCache { scope, ..direct };
            redirected.remember(&url, credentials.clone());
            assert!(direct.get_url(&url, &Username::none()).is_none());
            assert!(
                direct
                    .get_realm(Realm::from(&url), Username::none())
                    .is_none()
            );
        }

        direct.remember(&url, credentials.clone());
        assert_eq!(
            direct.get_url(&url, &Username::none()),
            Some(credentials.clone())
        );
        assert_eq!(
            direct.get_realm(Realm::from(&url), Username::none()),
            Some(credentials)
        );
        Ok(())
    }

    #[test]
    fn test_url_with_credentials() {
        let username = Username::new(Some(String::from("username")));
        let password = Password::new(String::from("password"));
        let credentials = Arc::new(Authentication::from(Credentials::Basic {
            username: username.clone(),
            password: Some(password),
        }));
        let cache = AuthCache::default();
        // Insert with URL with credentials and get with redacted URL.
        let url = SafeUrl::parse("https://username:password@example.com/foobar").unwrap();
        let request = Request::new(http::Method::GET, url.clone().into_unsafe_url());
        cache.shared.insert(&url, credentials.clone());
        assert_eq!(
            cache.for_request(&request, None).get_url(&url, &username),
            Some(credentials.clone())
        );
        // Insert with redacted URL and get with URL with credentials.
        let url = SafeUrl::parse("https://username:password@second-example.com/foobar").unwrap();
        let request = Request::new(http::Method::GET, url.clone().into_unsafe_url());
        cache.shared.insert(&url, credentials.clone());
        assert_eq!(
            cache.for_request(&request, None).get_url(&url, &username),
            Some(credentials.clone())
        );
    }
}
