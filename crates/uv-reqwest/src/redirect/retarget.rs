//! Apply the origin boundary before attaching any credentials supplied
//! by the destination URL.

use http::{HeaderMap, HeaderValue};

use super::location::{registry_error, remove_userinfo};
use super::Profile;
use crate::async_impl::request::extract_authority;
use crate::header::{AUTHORIZATION, COOKIE, HOST, PROXY_AUTHORIZATION, REFERER, WWW_AUTHENTICATE};
use crate::{Request, Url};

// Bound to the value so a replacement header (for example, a password
// filled in from the keyring) cannot be attributed to the server.
#[derive(Clone)]
struct LocationAuthorization(HeaderValue);

impl Request {
    /// The current authorization header if its value comes from redirect
    /// userinfo. Only [`Policy::registry`](super::Policy::registry) uses
    /// such credentials. They are server-controlled.
    ///
    /// For example, a package manager can distinguish a server-supplied
    /// download token from a local password when handling a listing.
    pub fn location_authorization(&self) -> Option<&HeaderValue> {
        let supplied = self.extensions().get::<LocationAuthorization>()?;
        let mut values = self.headers().get_all(AUTHORIZATION).iter();
        (values.next()? == supplied.0 && values.next().is_none()).then_some(&supplied.0)
    }
}

pub(super) fn retarget(
    mut req: Request,
    mut previous: Url,
    mut next: Url,
    profile: Profile,
    referer: bool,
    shares_scope: impl FnOnce(super::Redirect<'_>) -> bool,
) -> crate::Result<Request> {
    let registry = profile == Profile::Registry;
    let cross_origin = previous.origin() != next.origin();
    let shared = shares_scope(super::Redirect {
        from: &previous,
        to: &next,
    });
    if cross_origin || !shared {
        remove_sensitive_headers(req.headers_mut());

        // Unknown extension types may carry credentials for the previous origin.
        let timeout = req.timeout().copied();
        req.extensions_mut().clear();
        if timeout.is_some() {
            *req.timeout_mut() = timeout;
        }
    }
    let headers = req.headers_mut();
    let downgrade = previous.scheme() == "https" && next.scheme() == "http";
    if !shared || downgrade || (registry && cross_origin) {
        // A registry may redirect through signed artifact URLs.
        headers.remove(REFERER);
    } else if referer && (!registry || headers.contains_key(REFERER)) {
        previous.set_fragment(None);
        if let Ok(value) = previous.as_str().parse() {
            headers.insert(REFERER, value);
        }
    }

    if registry && (!next.username().is_empty() || next.password().is_some()) {
        // The request builder treats an undecodable password as absent.
        // For a server-supplied credential that would silently change it.
        let had_password = next.password().is_some();
        match extract_authority(&mut next) {
            Some((username, password)) if !had_password || password.is_some() => {
                let header = crate::util::basic_auth(username, password);
                headers.insert(AUTHORIZATION, header.clone());
                req.extensions_mut().insert(LocationAuthorization(header));
            }
            _ => {
                return Err(registry_error(
                    "redirect credentials are not UTF-8",
                    previous,
                ))
            }
        }
    } else {
        remove_userinfo(&mut next);
    }
    *req.url_mut() = next;
    Ok(req)
}

fn remove_sensitive_headers(headers: &mut HeaderMap) {
    for name in [
        AUTHORIZATION,
        COOKIE,
        PROXY_AUTHORIZATION,
        WWW_AUTHENTICATE,
        HOST,
    ] {
        headers.remove(name);
    }
    headers.remove("cookie2");

    // If any value is sensitive, discard the entire field (including duplicates).
    let sensitive = headers
        .iter()
        .filter(|(_, value)| value.is_sensitive())
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    for name in sensitive {
        headers.remove(name);
    }
}
