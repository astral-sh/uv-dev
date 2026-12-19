use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::Duration;

use anyhow::Result;
use futures::TryFutureExt;
use futures::future::try_join;
use test_case::test_case;
use tokio::io::AsyncWriteExt;
use uv_reqwest::{Client, StatusCode};
use uv_reqwest_middleware::ClientBuilder;
use uv_reqwest_retry::{RetryCount, RetryTransientMiddleware, policies::ExponentialBackoff};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Respond, ResponseTemplate};

use crate::helpers::SimpleServer;

struct RetryResponder(Arc<AtomicU32>, u32, u16);

impl RetryResponder {
    fn new(retries: u32, status_code: u16) -> Self {
        Self(Arc::new(AtomicU32::new(0)), retries, status_code)
    }
}

impl Respond for RetryResponder {
    fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
        let mut retries = self.0.load(Ordering::SeqCst);
        retries += 1;
        self.0.store(retries, Ordering::SeqCst);

        if retries + 1 >= self.1 {
            ResponseTemplate::new(200)
        } else {
            ResponseTemplate::new(self.2)
        }
    }
}

#[test_case(500)]
#[test_case(501)]
#[test_case(502)]
#[test_case(503)]
#[test_case(504)]
#[test_case(505)]
#[test_case(506)]
#[test_case(507)]
#[test_case(508)]
#[test_case(510)]
#[test_case(511)]
#[test_case(408)]
#[test_case(429)]
#[tokio::test]
async fn assert_retry_succeeds(status: u16) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/foo"))
        .respond_with(RetryResponder::new(3, status))
        .expect(2)
        .mount(&server)
        .await;

    let client = ClientBuilder::new(Client::new())
        .with(RetryTransientMiddleware::new_with_policy(
            ExponentialBackoff::builder()
                .retry_bounds(
                    std::time::Duration::from_millis(30),
                    std::time::Duration::from_millis(100),
                )
                .build_with_max_retries(3),
        ))
        .build();

    let response = client
        .get(format!("{}/foo", server.uri()))
        .send()
        .await
        .expect("call failed");
    assert_eq!(response.status(), StatusCode::OK);
}

#[test_case(200, StatusCode::OK)]
#[test_case(201, StatusCode::CREATED)]
#[test_case(202, StatusCode::ACCEPTED)]
#[test_case(203, StatusCode::NON_AUTHORITATIVE_INFORMATION)]
#[test_case(204, StatusCode::NO_CONTENT)]
#[test_case(205, StatusCode::RESET_CONTENT)]
#[test_case(206, StatusCode::PARTIAL_CONTENT)]
#[test_case(207, StatusCode::MULTI_STATUS)]
#[test_case(226, StatusCode::IM_USED)]
#[test_case(300, StatusCode::MULTIPLE_CHOICES)]
#[test_case(301, StatusCode::MOVED_PERMANENTLY)]
#[test_case(302, StatusCode::FOUND)]
#[test_case(303, StatusCode::SEE_OTHER)]
#[test_case(304, StatusCode::NOT_MODIFIED)]
#[test_case(307, StatusCode::TEMPORARY_REDIRECT)]
#[test_case(308, StatusCode::PERMANENT_REDIRECT)]
#[test_case(400, StatusCode::BAD_REQUEST)]
#[test_case(401, StatusCode::UNAUTHORIZED)]
#[test_case(402, StatusCode::PAYMENT_REQUIRED)]
#[test_case(403, StatusCode::FORBIDDEN)]
#[test_case(404, StatusCode::NOT_FOUND)]
#[test_case(405, StatusCode::METHOD_NOT_ALLOWED)]
#[test_case(406, StatusCode::NOT_ACCEPTABLE)]
#[test_case(407, StatusCode::PROXY_AUTHENTICATION_REQUIRED)]
#[test_case(409, StatusCode::CONFLICT)]
#[test_case(410, StatusCode::GONE)]
#[test_case(411, StatusCode::LENGTH_REQUIRED)]
#[test_case(412, StatusCode::PRECONDITION_FAILED)]
#[test_case(413, StatusCode::PAYLOAD_TOO_LARGE)]
#[test_case(414, StatusCode::URI_TOO_LONG)]
#[test_case(415, StatusCode::UNSUPPORTED_MEDIA_TYPE)]
#[test_case(416, StatusCode::RANGE_NOT_SATISFIABLE)]
#[test_case(417, StatusCode::EXPECTATION_FAILED)]
#[test_case(418, StatusCode::IM_A_TEAPOT)]
#[test_case(421, StatusCode::MISDIRECTED_REQUEST)]
#[test_case(422, StatusCode::UNPROCESSABLE_ENTITY)]
#[test_case(423, StatusCode::LOCKED)]
#[test_case(424, StatusCode::FAILED_DEPENDENCY)]
#[test_case(426, StatusCode::UPGRADE_REQUIRED)]
#[test_case(428, StatusCode::PRECONDITION_REQUIRED)]
#[test_case(431, StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE)]
#[test_case(451, StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS)]
#[tokio::test]
async fn assert_no_retry(status: u16, expected: StatusCode) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/foo"))
        .respond_with(ResponseTemplate::new(status))
        .expect(1)
        .mount(&server)
        .await;

    let client = ClientBuilder::new(Client::new())
        .with(RetryTransientMiddleware::new_with_policy(
            ExponentialBackoff::builder()
                .retry_bounds(
                    std::time::Duration::from_millis(30),
                    std::time::Duration::from_millis(100),
                )
                .build_with_max_retries(1),
        ))
        .build();

    let response = client
        .get(format!("{}/foo", server.uri()))
        .send()
        .await
        .expect("call failed");
    assert_eq!(response.status(), expected);
}

struct RetryTimeoutResponder(Arc<AtomicU32>, u32, std::time::Duration);

impl RetryTimeoutResponder {
    fn new(retries: u32, initial_timeout: std::time::Duration) -> Self {
        Self(Arc::new(AtomicU32::new(0)), retries, initial_timeout)
    }
}

impl Respond for RetryTimeoutResponder {
    fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
        let mut retries = self.0.load(Ordering::SeqCst);
        retries += 1;
        self.0.store(retries, Ordering::SeqCst);

        if retries + 1 >= self.1 {
            ResponseTemplate::new(200)
        } else {
            ResponseTemplate::new(500).set_delay(self.2)
        }
    }
}

#[tokio::test]
async fn assert_retry_on_request_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/foo"))
        .respond_with(RetryTimeoutResponder::new(
            3,
            std::time::Duration::from_millis(1000),
        ))
        .expect(2)
        .mount(&server)
        .await;

    let reqwest_client = Client::builder().build().unwrap();
    let client = ClientBuilder::new(reqwest_client)
        .with(RetryTransientMiddleware::new_with_policy(
            ExponentialBackoff::builder()
                .retry_bounds(
                    std::time::Duration::from_millis(30),
                    std::time::Duration::from_millis(100),
                )
                .build_with_max_retries(3),
        ))
        .build();

    let resp = client
        .get(format!("{}/foo", server.uri()))
        .timeout(std::time::Duration::from_millis(10))
        .send()
        .await
        .expect("call failed");

    assert_eq!(resp.status(), 200);
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

async fn assert_retries(
    server: &SimpleServer,
    serve: impl Future<Output = Result<()>>,
    retries: u32,
) -> Result<()> {
    let policy = ExponentialBackoff::builder()
        .retry_bounds(Duration::from_millis(30), Duration::from_millis(100))
        .build_with_max_retries(3);
    let client = ClientBuilder::new(Client::builder().no_proxy().build()?)
        .with(RetryTransientMiddleware::new_with_policy(policy))
        .build();

    // Bound the whole exchange so a slow test runner cannot trigger a request retry.
    let request = client
        .get(server.uri()?)
        .send()
        .map_err(anyhow::Error::from);
    let (response, ()) =
        tokio::time::timeout(Duration::from_secs(10), try_join(request, serve)).await??;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.extensions().get::<RetryCount>(),
        Some(&RetryCount::new(retries))
    );
    Ok(())
}

#[tokio::test]
async fn assert_retry_on_incomplete_message() -> Result<()> {
    let server = SimpleServer::new().await?;
    let serve = async {
        // A truncated status line is incomplete but still a valid HTTP prefix.
        server.respond(b"HTTP/1.1").await?;
        server.respond(b"HTTP/1.1").await?;
        server.respond(b"HTTP/1.1").await?;
        server.respond(OK).await
    };
    assert_retries(&server, serve, 3).await
}

#[tokio::test]
async fn assert_retry_on_close_before_response() -> Result<()> {
    let server = SimpleServer::new().await?;
    let serve = async {
        server.accept_get().await?.shutdown().await?;
        server.respond(OK).await
    };
    assert_retries(&server, serve, 1).await
}

#[tokio::test]
async fn assert_retry_on_connection_reset_by_peer() -> Result<()> {
    let server = SimpleServer::new().await?;
    let serve = async {
        // Zero linger sends a TCP reset when the stream is dropped.
        server.accept_get().await?.set_zero_linger()?;
        server.respond(OK).await
    };
    assert_retries(&server, serve, 1).await
}
