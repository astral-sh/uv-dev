use std::fmt;

use uv_reqwest::Request;

use uv_redacted::SafeUrl;

/// Providers match the full service URL. A CDN can embed a signature in any
/// part of a redirect URL, so its diagnostic label contains only the origin.
#[derive(Clone, Copy)]
pub(crate) enum AuthTarget<'a> {
    Direct(&'a SafeUrl),
    Redirect {
        service: &'a SafeUrl,
        origin: &'a SafeUrl,
    },
}

impl<'a> From<&'a Request> for AuthTarget<'a> {
    fn from(request: &'a Request) -> Self {
        let service = SafeUrl::ref_cast(request.url());
        if request.redirect_count() == 0 {
            Self::Direct(service)
        } else {
            Self::Redirect {
                service,
                origin: SafeUrl::ref_cast(request.diagnostic_url()),
            }
        }
    }
}

impl<'a> AuthTarget<'a> {
    pub(crate) fn is_redirect(self) -> bool {
        matches!(self, Self::Redirect { .. })
    }

    pub(crate) fn service(self) -> &'a SafeUrl {
        match self {
            Self::Direct(service) | Self::Redirect { service, .. } => service,
        }
    }

    pub(crate) fn with_service(self, service: &'a SafeUrl) -> Self {
        match self {
            Self::Direct(_) => Self::Direct(service),
            Self::Redirect { origin, .. } => Self::Redirect { service, origin },
        }
    }
}

impl fmt::Display for AuthTarget<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct(url) | Self::Redirect { origin: url, .. } => url.fmt(f),
        }
    }
}
