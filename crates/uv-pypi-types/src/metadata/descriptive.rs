use uv_redacted::{ReportUrl, SafeUrl};

use super::{Headers, ResolutionMetadata};

/// Descriptive fields available when inspecting an installed distribution.
#[derive(Default)]
pub struct DescriptiveMetadata {
    pub summary: Option<String>,
    pub home_page: Option<ReportUrl>,
    pub author: Option<String>,
    pub author_email: Option<String>,
    pub license: Option<String>,
    pub license_expression: Option<String>,
}

impl DescriptiveMetadata {
    /// Parse descriptive fields independently of the requirements from the same headers.
    pub fn parse(content: &[u8]) -> (Self, Option<ResolutionMetadata>) {
        let headers = Headers::parse(content);
        let field = |name| {
            headers
                .get_first_value(name)
                .ok()
                .flatten()
                .filter(|value| !value.trim().is_empty())
        };
        let description = Self {
            summary: field("Summary"),
            home_page: field("Home-page")
                .as_deref()
                .and_then(homepage_url)
                .or_else(|| project_homepage(&headers)),
            author: field("Author"),
            author_email: field("Author-email"),
            license: field("License"),
            license_expression: field("License-Expression"),
        };
        (description, ResolutionMetadata::from_headers(&headers).ok())
    }
}

/// Projects may declare a homepage in a labeled project URL (PEP 753).
fn project_homepage(headers: &Headers<'_>) -> Option<ReportUrl> {
    headers.message.all("Project-URL").find_map(|header| {
        let entry = header.decoded_value().ok()?;
        let (name, url) = entry.split_once(',')?;
        let name = name
            .chars()
            .filter(|c| !(c.is_ascii_punctuation() || c.is_ascii_whitespace()))
            .map(|c| c.to_ascii_lowercase());
        if name.eq("homepage".chars()) {
            homepage_url(url.trim())
        } else {
            None
        }
    })
}

fn homepage_url(value: &str) -> Option<ReportUrl> {
    let url = SafeUrl::parse(value).ok()?;
    url.host_str()?;
    Some(url.into_report_url())
}
