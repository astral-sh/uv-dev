//! Parse redirect targets independently of body replay or transport selection.

use http::HeaderMap;
use iri_string::types::{UriAbsoluteStr, UriReferenceStr};

use super::Profile;
use crate::header::LOCATION;
use crate::into_url::try_uri;
use crate::Url;

/// Standard HTTP clients return malformed redirects to the caller. A
/// registry should surface a configuration error if it promises a file
/// but the response supplies no usable location.
pub(super) fn resolve(
    previous: &Url,
    headers: &HeaderMap,
    profile: Profile,
) -> crate::Result<Option<Url>> {
    let location = headers
        .get(LOCATION)
        .ok_or("redirect has no Location header")
        .and_then(|value| {
            value
                .to_str()
                .map_err(|_| "redirect Location contains non-ASCII characters")
        });
    match profile {
        Profile::Standard => Ok(location.ok().and_then(|value| resolve_uri(previous, value))),
        Profile::Registry => location
            .and_then(|value| resolve_registry_url(previous, value))
            .map(Some)
            .map_err(|reason| registry_error(reason, previous.clone())),
    }
}

/// The caller's policy gets to stop before scheme checks, so even a
/// redirect to an unsupported scheme can be inspected without following it.
pub(super) fn validate_scheme(
    target: &Url,
    previous: &Url,
    profile: Profile,
    https_only: bool,
) -> crate::Result<()> {
    match target.scheme() {
        "https" => Ok(()),
        "http" if !https_only => Ok(()),
        "http" if profile == Profile::Registry => Err(registry_error(
            "redirect destination must use HTTPS",
            previous.clone(),
        )),
        "http" => {
            let target = redact_url(target.clone());
            Err(crate::error::redirect(
                crate::error::url_bad_scheme(target.clone()),
                target,
            ))
        }
        _ if profile == Profile::Registry => Err(registry_error(
            "redirect destination must use HTTP or HTTPS",
            previous.clone(),
        )),
        _ => Err(crate::error::url_bad_scheme(redact_url(target.clone()))),
    }
}

fn resolve_registry_url(previous: &Url, location: &str) -> Result<Url, &'static str> {
    // uv interprets a Location with its own scheme as an absolute URL,
    // even when it matches the base scheme (e.g. `https:mirror.example`).
    let target = match Url::parse(location) {
        Err(url::ParseError::RelativeUrlWithoutBase) => previous.join(location),
        absolute => absolute,
    };
    let mut next = target.map_err(|_| "redirect Location is not a valid URL")?;
    if let Some(fragment) = previous.fragment() {
        next.set_fragment(Some(fragment));
    }
    try_uri(&next).map_err(|_| "redirect Location is not a valid HTTP URI")?;
    Ok(next)
}

// Use tower-http 0.6.8's RFC 3986 resolution. Browser-style URL resolution
// can interpret malformed inputs (such as backslashes) as a new authority.
fn resolve_uri(previous: &Url, location: &str) -> Option<Url> {
    let base = UriAbsoluteStr::new(previous.as_str()).ok()?;
    let reference = UriReferenceStr::new(location).ok()?;
    let resolved = reference.resolve_against(base).to_string();
    let uri = resolved.parse::<http::Uri>().ok()?;
    let mut url = Url::parse(&resolved).ok()?;
    url.set_fragment(None);
    if matches!(url.scheme(), "http" | "https") {
        let host = uri.host()?;
        let same_host = match url.host()? {
            url::Host::Ipv6(address) => {
                host.strip_prefix('[')?
                    .strip_suffix(']')?
                    .parse::<std::net::Ipv6Addr>()
                    .ok()?
                    == address
            }
            _ => host.eq_ignore_ascii_case(url.host_str()?),
        };
        if uri.scheme().is_none()
            || !same_host
            || url.path() != uri.path()
            || url.query() != uri.query()
        {
            // Dispatch uses a Url. Replaying a body requires that it
            // describe the same target as the resolved URI.
            return None;
        }
    }
    Some(url)
}

pub(super) fn registry_error(reason: &'static str, previous: Url) -> crate::Error {
    crate::error::redirect(reason, redact_url(previous))
}

/// Keep only the origin for errors involving server-supplied URLs. Signed
/// credentials can occur anywhere in the path as well as in the query.
pub(crate) fn redact_url(mut url: Url) -> Url {
    if !matches!(url.scheme(), "http" | "https") {
        return Url::parse("about:blank").expect("valid literal");
    }
    remove_userinfo(&mut url);
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    url
}

pub(super) fn remove_userinfo(url: &mut Url) {
    let _ = url.set_username("");
    let _ = url.set_password(None);
}

#[test]
fn ordinary_redirects_require_an_unambiguous_target() {
    let base = Url::parse("https://index.example/simple/").unwrap();
    for location in [
        "https:other.example",
        "https:///other.example",
        "/file with spaces",
        "//2130706433/file",
        "/file?signature='",
    ] {
        assert_eq!(resolve_uri(&base, location), None, "{location}");
    }
    for (location, target) in [
        (
            "../file?signature=%2f%aa+0",
            "https://index.example/file?signature=%2f%aa+0",
        ),
        ("//INDEX.example:443", "https://index.example/"),
        ("https://[2001:0db8::1]?q", "https://[2001:db8::1]/?q"),
    ] {
        assert_eq!(resolve_uri(&base, location).unwrap().as_str(), target);
    }
}
