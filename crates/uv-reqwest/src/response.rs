use url::Url;

impl crate::Response {
    /// Decode the body as UTF-8, replacing invalid sequences with [`char::REPLACEMENT_CHARACTER`].
    ///
    /// This ignores the `Content-Type` charset and retains any UTF-8 byte order mark
    /// regardless of whether the `charset` feature is enabled.
    pub async fn text_utf8_lossy(self) -> crate::Result<String> {
        let full = self.bytes().await?;
        Ok(String::from_utf8_lossy(&full).into_owned())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResponseUrl(pub Url);

/// Extension trait for http::response::Builder objects
///
/// Allows the user to add a `Url` to the http::Response
pub trait ResponseBuilderExt {
    /// A builder method for the `http::response::Builder` type that allows the user to add a `Url`
    /// to the `http::Response`
    fn url(self, url: Url) -> Self;
}

impl ResponseBuilderExt for http::response::Builder {
    fn url(self, url: Url) -> Self {
        self.extension(ResponseUrl(url))
    }
}

#[cfg(test)]
mod tests {
    use super::{ResponseBuilderExt, ResponseUrl};
    use http::response::Builder;
    use url::Url;

    #[test]
    fn test_response_builder_ext() {
        let url = Url::parse("http://example.com").unwrap();
        let response = Builder::new()
            .status(200)
            .url(url.clone())
            .body(())
            .unwrap();

        assert_eq!(
            response.extensions().get::<ResponseUrl>(),
            Some(&ResponseUrl(url))
        );
    }
}
