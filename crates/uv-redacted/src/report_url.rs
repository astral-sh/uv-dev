use std::fmt::{self, Display};

use serde::Serialize;

use crate::SafeUrl;
use crate::policy::{SerializationPolicy, Stripped};

/// A URL for command output. Construction removes sensitive userinfo with
/// [`SafeUrl::remove_credentials`]. It drops the entire query and fragment
/// because services can put credentials in arbitrary parameters.
///
/// ```
/// use uv_redacted::SafeUrl;
///
/// let request = SafeUrl::parse("https://user:password@example.org/pkg.whl?ticket=secret#part")?;
/// let report = request.to_report_url();
/// assert_eq!(report.as_url().as_str(), "https://example.org/pkg.whl");
/// assert_eq!(request.query(), Some("ticket=secret"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// ```compile_fail
/// use uv_redacted::SafeUrl;
///
/// let mut report = SafeUrl::parse("https://example.org/pkg.whl")?.into_report_url();
/// report.set_query(Some("ticket=secret"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ReportUrl(SafeUrl<Stripped>);

impl<P: SerializationPolicy> SafeUrl<P> {
    /// Prepare a [`ReportUrl`] for command output.
    #[must_use]
    pub fn to_report_url(&self) -> ReportUrl {
        self.clone().into_report_url()
    }

    /// Prepare a [`ReportUrl`] from an owned URL.
    #[must_use]
    pub fn into_report_url(self) -> ReportUrl {
        let mut url = self.with_policy(Stripped);
        url.remove_credentials();
        url.set_query(None);
        url.set_fragment(None);
        ReportUrl(url)
    }
}

impl ReportUrl {
    /// Describe this location relative to the given URL when both share an origin.
    pub fn relative_to<P: SerializationPolicy>(&self, base: &SafeUrl<P>) -> String {
        let SafeUrl(target, _) = &self.0;
        let Some(mut reference) = base.0.make_relative(target) else {
            return target.to_string();
        };
        if let Some(first) = reference.split('/').next()
            && first.contains(':')
        {
            reference.insert_str(0, "./");
        }
        if base.0.join(&reference).as_ref().ok() == Some(target) {
            return reference;
        }
        target.to_string()
    }

    /// Borrow the URL to inspect its remaining components.
    pub fn as_url(&self) -> &SafeUrl {
        self.0.as_url()
    }

    /// Consume the report value to edit the URL or pass it to an external API.
    pub fn into_url(self) -> SafeUrl {
        self.0.into_url()
    }
}

impl Display for ReportUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for ReportUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}
