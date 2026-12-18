use std::error::Error;
use std::time::{Duration, SystemTime, SystemTimeError};
use std::{io, iter};

use http::status::StatusCode;
use http::{Extensions, Method};
use itertools::Itertools;
use rustls::{AlertDescription, Error as RustlsError};
use tracing::{debug, trace, warn};
use uv_reqwest::{Request, Response};
use uv_reqwest_middleware::{ClientWithMiddleware, Middleware, Next, RequestBuilder};
use uv_reqwest_retry::policies::ExponentialBackoff;
use uv_reqwest_retry::{
    RetryCount, RetryDecision, RetryError, RetryPolicy, Retryable, default_on_request_error,
    default_on_request_success,
};

use uv_redacted::SafeUrl;

use crate::WrappedReqwestError;

/// Run application retries around a whole middleware operation.
pub(crate) struct UvRetryMiddleware(pub(crate) ExponentialBackoff);

#[async_trait::async_trait]
impl Middleware for UvRetryMiddleware {
    async fn handle(
        &self,
        request: Request,
        extensions: &mut Extensions,
        next: Next<'_>,
    ) -> uv_reqwest_middleware::Result<Response> {
        let mut budget = RetryBudget::for_request(self.0, extensions);
        let result = budget.send(request, extensions, next).await;
        budget.finish(result)
    }
}

/// Spend reported by the streaming or cache operation that initiated this request.
#[derive(Clone)]
struct PriorRetries(u32);

/// A single application request can visit several destinations. Only replaying
/// a request after a transient failure spends its budget. Redirects, authentication
/// challenges and transparent transport retries do not.
pub(crate) struct RetryBudget {
    policy: ExponentialBackoff,
    started: SystemTime,
    prior: u32,
    retries: u32,
}

impl RetryBudget {
    fn new(policy: ExponentialBackoff) -> Self {
        Self {
            policy,
            started: SystemTime::now(),
            prior: 0,
            retries: 0,
        }
    }

    pub(crate) fn for_request(policy: ExponentialBackoff, extensions: &mut Extensions) -> Self {
        Self {
            prior: extensions.remove::<PriorRetries>().map_or(0, |n| n.0),
            ..Self::new(policy)
        }
    }

    fn retry_delay(&self, retryable: Option<&Retryable>) -> Option<Duration> {
        if retryable != Some(&Retryable::Transient) {
            return None;
        }
        let now = SystemTime::now();
        match self
            .policy
            .should_retry(self.started, self.prior + self.retries)
        {
            RetryDecision::DoNotRetry => None,
            RetryDecision::Retry { execute_after } => {
                Some(execute_after.duration_since(now).unwrap_or_default())
            }
        }
    }

    pub(crate) async fn send(
        &mut self,
        mut request: Request,
        extensions: &mut Extensions,
        next: Next<'_>,
    ) -> uv_reqwest_middleware::Result<Response> {
        loop {
            let replay = request.try_clone();
            let result = next.clone().run(request, extensions).await;
            let Some(replay) = replay else {
                return result;
            };
            let Some(delay) = self.retry_delay(classify(replay.method(), &result).as_ref()) else {
                return result;
            };
            drop(result);
            // Users can filter retry timing separately from uv's debug logs.
            warn!(
                target: "uv_reqwest_retry::middleware",
                "Retry attempt #{}. Sleeping {delay:?} before the next attempt",
                self.retries
            );
            tokio::time::sleep(delay).await;
            self.retries += 1;
            request = replay;
        }
    }

    /// Report local retries once, including on failures between sends (such as an
    /// invalid redirect) and deadlines that interrupt a retry in progress.
    pub(crate) fn finish(
        self,
        result: uv_reqwest_middleware::Result<Response>,
    ) -> uv_reqwest_middleware::Result<Response> {
        match result {
            Ok(mut response) => {
                if self.retries > 0 {
                    response
                        .extensions_mut()
                        .insert(RetryCount::new(self.retries));
                }
                Ok(response)
            }
            Err(err) => {
                let error = match self.retries {
                    0 => RetryError::Error(err),
                    retries => RetryError::WithRetries { retries, err },
                };
                Err(uv_reqwest_middleware::Error::middleware(error))
            }
        }
    }
}

fn classify(method: &Method, res: &uv_reqwest_middleware::Result<Response>) -> Option<Retryable> {
    let retryable = match res {
        Ok(success) => default_on_request_success(success),
        Err(err) => retryable_on_request_failure_inner(err, Some(method)),
    };

    // Log on transient errors
    if retryable == Some(Retryable::Transient) {
        match res {
            Ok(response) => {
                debug!(
                    "Transient request failure for: {}",
                    SafeUrl::ref_cast(&response.diagnostic_url())
                );
            }
            Err(err) => {
                let url = request_error_url(err);
                let redact = |message: &str| {
                    url.map_or_else(|| message.to_owned(), |url| url.redact_in(message))
                };
                let context = iter::successors(err.source(), |&err| err.source())
                    .map(|err| format!("  Caused by: {}", redact(&err.to_string())))
                    .join("\n");
                let error = redact(&err.to_string());
                debug!(
                    "Transient request failure for `{}`: {error}\n{context}",
                    url.map_or_else(|| "unknown URL".to_owned(), ToString::to_string)
                );
            }
        }
    }
    retryable
}

/// Outer retry state for operations that can fail while consuming a response body.
pub struct RetryState {
    budget: RetryBudget,
    url: SafeUrl,
}

impl RetryState {
    /// Start a retry budget for a download.
    pub fn start(retry_policy: ExponentialBackoff, url: impl Into<SafeUrl>) -> Self {
        Self {
            budget: RetryBudget::new(retry_policy),
            url: url.into(),
        }
    }

    /// The number of retries across all requests.
    ///
    /// Includes retries reported by the HTTP middleware.
    pub(crate) fn total_retries(&self) -> u32 {
        self.budget.retries
    }

    /// The total duration from the first request to the (failure) of the last request.
    pub(crate) fn duration(&self) -> Result<Duration, SystemTimeError> {
        self.budget.started.elapsed()
    }

    /// Send with the budget left after earlier sends and body reads. Counts returned
    /// by middleware are local to this send, so each retry is added only once.
    pub async fn send(
        &mut self,
        mut request: RequestBuilder,
    ) -> uv_reqwest_middleware::Result<Response> {
        self.seed(request.extensions());
        self.record(request.send().await)
    }

    /// Execute a pre-built request against the same budget.
    pub(crate) async fn execute(
        &mut self,
        client: &ClientWithMiddleware,
        request: Request,
    ) -> uv_reqwest_middleware::Result<Response> {
        let mut extensions = Extensions::new();
        self.seed(&mut extensions);
        self.record(
            client
                .execute_with_extensions(request, &mut extensions)
                .await,
        )
    }

    fn seed(&self, extensions: &mut Extensions) {
        if self.budget.retries > 0 {
            extensions.insert(PriorRetries(self.budget.retries));
        }
    }

    /// Count retries when headers or an error arrive, even if the body later fails.
    fn record(
        &mut self,
        result: uv_reqwest_middleware::Result<Response>,
    ) -> uv_reqwest_middleware::Result<Response> {
        self.budget.retries += match &result {
            Ok(response) => response
                .extensions()
                .get::<RetryCount>()
                .map_or(0, |retries| retries.value()),
            Err(uv_reqwest_middleware::Error::Middleware(err)) => {
                match err.downcast_ref::<RetryError>() {
                    Some(RetryError::WithRetries { retries, .. }) => *retries,
                    Some(RetryError::Error(_)) | None => 0,
                }
            }
            Err(uv_reqwest_middleware::Error::Reqwest(_)) => 0,
        };
        result
    }

    /// Determines whether request should be retried.
    ///
    /// Takes the number of retries from nested layers associated with the specific `err` type as
    /// `error_retries`.
    ///
    /// Returns the backoff duration if the request should be retried.
    #[must_use]
    pub fn should_retry(
        &mut self,
        err: &(dyn Error + 'static),
        error_retries: u32,
    ) -> Option<Duration> {
        // If the middleware performed any retries, consider them in our budget.
        self.budget.retries += error_retries;
        let delay = self
            .budget
            .retry_delay(retryable_on_request_failure(err).as_ref())?;
        self.budget.retries += 1;
        Some(delay)
    }

    /// Wait before retrying the request.
    pub async fn sleep_backoff(&self, duration: Duration) {
        debug!(
            "Transient failure while handling response from `{}`; retrying after {:.1}s...",
            self.url,
            duration.as_secs_f32(),
        );
        // TODO(konsti): Should we show a spinner plus a message in the CLI while
        // waiting?
        tokio::time::sleep(duration).await;
    }
}

/// Whether the error looks like a network error that should be retried.
///
/// This is an extension over [`uv_reqwest_middleware::default_on_request_failure`], which is missing
/// a number of cases:
/// * Inside the reqwest or reqwest-middleware error is an `io::Error` such as a broken pipe
/// * When streaming a response, a reqwest error may be hidden several layers behind errors
///   of different crates processing the stream, including `io::Error` layers
/// * Any `h2` error
pub fn retryable_on_request_failure(err: &(dyn Error + 'static)) -> Option<Retryable> {
    retryable_on_request_failure_inner(err, None)
}

fn retryable_on_request_failure_inner(
    err: &(dyn Error + 'static),
    method: Option<&Method>,
) -> Option<Retryable> {
    // First, try to show a nice trace log
    if let Some((Some(status), Some(url))) = find_source::<WrappedReqwestError>(&err)
        .map(|request_err| (request_err.status(), request_err.url()))
    {
        trace!(
            "Considering retry of response HTTP {status} for `{url}`",
            url = SafeUrl::from_url(url.clone())
        );
    } else if let Some(url) = request_error_url(err) {
        trace!(
            "Considering retry of error: {}",
            url.redact_in(&format!("{err:?}"))
        );
    } else {
        trace!("Considering retry of error: {err:?}");
    }

    let mut has_known_error = false;
    // Custom I/O errors and stream wrappers can hide a retryable `reqwest` or I/O error.
    // Walk the source chain to find it.
    let mut current_source = Some(err);
    while let Some(source) = current_source {
        // Handle different kinds of reqwest error nesting not accessible by downcast.
        let reqwest_err = if let Some(reqwest_err) = source.downcast_ref::<uv_reqwest::Error>() {
            Some(reqwest_err)
        } else if let Some(reqwest_err) = source
            .downcast_ref::<WrappedReqwestError>()
            .and_then(|err| err.inner())
        {
            Some(reqwest_err)
        } else if let Some(uv_reqwest_middleware::Error::Reqwest(reqwest_err)) =
            source.downcast_ref::<uv_reqwest_middleware::Error>()
        {
            Some(reqwest_err)
        } else {
            None
        };

        if let Some(reqwest_err) = reqwest_err {
            has_known_error = true;
            if is_tls_certificate_error(reqwest_err) {
                trace!("Fatal nested reqwest TLS certificate error");
                return Some(Retryable::Fatal);
            }
            // Only act on `Transient` here. Even if the default strategy returns `Fatal`,
            // the HTTP status or an error further down the chain may warrant a retry.
            if default_on_request_error(reqwest_err) == Some(Retryable::Transient) {
                trace!("Transient nested reqwest error");
                return Some(Retryable::Transient);
            }
            if is_retryable_status_error(reqwest_err) {
                trace!("Transient nested reqwest status code error");
                return Some(Retryable::Transient);
            }

            // Hyper's dropped dispatch task is a request error with no public discriminator.
            // It may have sent the request, so only replay it if the HTTP method is safe.
            if reqwest_err.is_request() && method.is_some_and(Method::is_safe) {
                trace!("Transient unclassified reqwest request error for safe method");
                return Some(Retryable::Transient);
            }

            trace!("Fatal nested reqwest error");
        } else if source.downcast_ref::<h2::Error>().is_some() {
            // All h2 errors look like errors that should be retried
            // https://github.com/astral-sh/uv/issues/15916
            trace!("Transient nested h2 error");
            return Some(Retryable::Transient);
        } else if let Some(io_err) = source.downcast_ref::<io::Error>() {
            has_known_error = true;
            let retryable_io_err_kinds = [
                // https://github.com/astral-sh/uv/issues/12054
                io::ErrorKind::BrokenPipe,
                // From reqwest-middleware
                io::ErrorKind::ConnectionAborted,
                // https://github.com/astral-sh/uv/issues/3514
                io::ErrorKind::ConnectionReset,
                // https://github.com/astral-sh/uv/issues/14699
                io::ErrorKind::InvalidData,
                // https://github.com/astral-sh/uv/issues/17697#issuecomment-3817060484
                io::ErrorKind::TimedOut,
                // https://github.com/astral-sh/uv/issues/9246
                io::ErrorKind::UnexpectedEof,
            ];
            if retryable_io_err_kinds.contains(&io_err.kind()) {
                trace!("Transient IO error: `{}`", io_err.kind());
                return Some(Retryable::Transient);
            }

            trace!(
                "Fatal IO error `{}`, not a transient IO error kind",
                io_err.kind()
            );
        }

        current_source = source.source();
    }

    if !has_known_error {
        trace!("Cannot retry error: neither an IO error nor a reqwest error");
    }

    None
}

/// An error type that supports URL-fallback and exponential-backoff retry logic.
///
/// Used by [`fetch_with_url_fallback`] to drive the retry loop without knowing the concrete error
/// type.
pub trait RetriableError: std::error::Error + Sized + 'static {
    /// Returns `true` if an alternative URL should be tried immediately (without backoff).
    fn should_try_next_url(&self) -> bool;

    /// Returns the number of inner retries already recorded in this error.
    fn retries(&self) -> u32;

    /// Wrap the error to indicate that the operation was retried `retries` times before failing.
    #[must_use]
    fn into_retried(self, retries: u32, duration: Duration) -> Self;
}

/// Whether the error is a status code error that is retryable.
///
/// Port of `uv_reqwest_retry::default_on_request_success`.
fn is_retryable_status_error(reqwest_err: &uv_reqwest::Error) -> bool {
    let Some(status) = reqwest_err.status() else {
        return false;
    };
    status.is_server_error()
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
}

fn is_tls_certificate_error(reqwest_err: &uv_reqwest::Error) -> bool {
    let Some(rustls_error) = find_source::<RustlsError>(reqwest_err) else {
        return false;
    };

    // TODO(konsti): https://github.com/seanmonstar/reqwest/issues/2819#issuecomment-5032072023
    match rustls_error {
        RustlsError::InvalidCertificate(_) | RustlsError::NoCertificatesPresented => true,
        RustlsError::AlertReceived(alert) => matches!(
            alert,
            AlertDescription::AccessDenied
                | AlertDescription::BadCertificate
                | AlertDescription::BadCertificateHashValue
                | AlertDescription::BadCertificateStatusResponse
                | AlertDescription::CertificateExpired
                | AlertDescription::CertificateRequired
                | AlertDescription::CertificateRevoked
                | AlertDescription::CertificateUnknown
                | AlertDescription::CertificateUnobtainable
                | AlertDescription::DecryptError
                | AlertDescription::NoCertificate
                | AlertDescription::UnknownCA
                | AlertDescription::UnsupportedCertificate
        ),
        _ => false,
    }
}

/// Finds the request URL for diagnostics, including transparent middleware and retry wrappers.
fn request_error_url<'a>(err: &'a (dyn Error + 'static)) -> Option<&'a SafeUrl> {
    iter::successors(Some(err), |&err| {
        if let Some(io_error) = err.downcast_ref::<io::Error>()
            && let Some(inner) = io_error.get_ref()
        {
            Some(inner as &(dyn Error + 'static))
        } else {
            err.source()
        }
    })
    .find_map(|err| {
        err.downcast_ref::<uv_reqwest::Error>()
            .and_then(uv_reqwest::Error::url)
            .or_else(|| {
                err.downcast_ref::<uv_reqwest_middleware::Error>()
                    .and_then(uv_reqwest_middleware::Error::url)
            })
            .or_else(|| {
                err.downcast_ref::<WrappedReqwestError>()
                    .and_then(|err| err.url())
            })
    })
    .map(SafeUrl::ref_cast)
}

/// Find the first source error of a specific type, including errors wrapped by [`io::Error`].
///
/// Inspired by <https://github.com/seanmonstar/reqwest/issues/1602#issuecomment-1220996681>
/// See <https://github.com/hyperium/h2/issues/862>
pub(crate) fn find_source<E: Error + 'static>(orig: &dyn Error) -> Option<&E> {
    let mut cause = orig.source();
    while let Some(err) = cause {
        if let Some(concrete_err) = err.downcast_ref() {
            return Some(concrete_err);
        }
        if let Some(io_err) = err.downcast_ref::<io::Error>()
            && let Some(inner_err) = io_err.get_ref()
        {
            if let Some(concrete_err) = inner_err.downcast_ref() {
                return Some(concrete_err);
            }
            cause = Some(inner_err);
            continue;
        }
        cause = err.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    use anyhow::Result;
    use insta::assert_debug_snapshot;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tracing_test::traced_test;
    use uv_reqwest::Client;
    use uv_reqwest_middleware::ClientWithMiddleware;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::retryable_on_request_failure;

    #[tokio::test]
    async fn unclassified_request_errors_respect_method() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url: SafeUrl = format!("http://{}", listener.local_addr()?).parse()?;
        let server = async {
            let (stream, _) = listener.accept().await?;
            let mut stream = BufReader::new(stream);
            let mut request = String::new();
            while stream.read_line(&mut request).await? != 0 {
                if request.ends_with("\r\n\r\n") {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"invalid HTTP response\r\n\r\n")
                .await
        };
        let client = Client::new();
        let (served, response) = tokio::join!(server, client.get(url.as_str()).send());
        served?;
        let error = response.expect_err("invalid response must fail");
        assert!(error.is_request());
        assert!(retryable_on_request_failure(&error).is_none());
        let result = Err(uv_reqwest_middleware::Error::Reqwest(error));
        assert!(classify(&Method::POST, &result).is_none());
        assert!(classify(&Method::HEAD, &result) == Some(Retryable::Transient));
        Ok(())
    }

    #[tokio::test]
    #[traced_test]
    async fn retry_logs_redact_signed_urls() -> Result<()> {
        let server = MockServer::start().await;
        Mock::given(path("/wheel"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let response = Client::new()
            .get(format!(
                "{}/wheel?sig=azure-secret&X-Amz-Signature=aws-secret",
                server.uri()
            ))
            .send()
            .await?;
        assert!(matches!(
            classify(&Method::GET, &Ok(response)),
            Some(Retryable::Transient)
        ));

        let response = Client::new()
            .get(format!(
                "{}/wheel?sig=azure-secret&X-Amz-Signature=aws-secret",
                server.uri()
            ))
            .send()
            .await?;
        let err = response
            .error_for_status()
            .expect_err("expected a 503 response");
        assert!(matches!(
            classify(&Method::GET, &Err(err.into())),
            Some(Retryable::Transient)
        ));

        let response = Client::new()
            .get(format!(
                "{}/wheel?sig=azure-secret&X-Amz-Signature=aws-secret",
                server.uri()
            ))
            .send()
            .await?;
        let err = response
            .error_for_status()
            .expect_err("expected a 503 response");
        let err =
            uv_reqwest_middleware::Error::middleware(uv_reqwest_retry::RetryError::WithRetries {
                retries: 1,
                err: err.into(),
            });
        assert!(matches!(
            classify(&Method::GET, &Err(err)),
            Some(Retryable::Transient)
        ));

        Mock::given(path("/simple"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", "/private-path?opaque=private-query"),
            )
            .mount(&server)
            .await;
        Mock::given(path("/private-path"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let response = Client::new()
            .get(format!("{}/simple", server.uri()))
            .send()
            .await?;
        assert!(classify(&Method::GET, &Ok(response)) == Some(Retryable::Transient));

        logs_assert(|lines| {
            let logs = lines.join("\n");
            assert!(logs.contains("Transient request failure"));
            assert!(logs.contains("Considering retry"));
            assert!(logs.contains("sig=****&X-Amz-Signature=****"));
            assert!(!logs.contains("azure-secret"));
            assert!(!logs.contains("aws-secret"));
            assert!(!logs.contains("private-path"));
            assert!(!logs.contains("private-query"));
            Ok(())
        });
        Ok(())
    }

    /// Enumerate which status codes we are retrying.
    #[tokio::test]
    async fn retried_status_codes() -> Result<()> {
        let server = MockServer::start().await;
        let client = Client::default();
        let middleware_client = ClientWithMiddleware::default();
        let mut retried = Vec::new();
        for status in 100..599 {
            // Test all standard status codes and an example for a non-RFC code used in the wild.
            if StatusCode::from_u16(status)?.canonical_reason().is_none() && status != 420 {
                continue;
            }

            Mock::given(path(format!("/{status}")))
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;

            let response = middleware_client
                .get(format!("{}/{}", server.uri(), status))
                .send()
                .await;

            let middleware_retry = classify(&Method::GET, &response) == Some(Retryable::Transient);

            let response = client
                .get(format!("{}/{}", server.uri(), status))
                .send()
                .await?;

            let uv_retry = match response.error_for_status() {
                Ok(_) => false,
                Err(err) => retryable_on_request_failure(&err) == Some(Retryable::Transient),
            };

            // Ensure we're retrying the same status code as `uv-reqwest-retry`. We may choose
            // to deviate from this later.
            assert_eq!(middleware_retry, uv_retry);
            if uv_retry {
                retried.push(status);
            }
        }

        assert_debug_snapshot!(retried, @"
        [
            100,
            102,
            103,
            408,
            429,
            500,
            501,
            502,
            503,
            504,
            505,
            506,
            507,
            508,
            510,
            511,
        ]
        ");

        Ok(())
    }
}
