use futures::FutureExt;
use std::sync::atomic::AtomicI8;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use test_case::test_case;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use uv_reqwest::Client;
use uv_reqwest::StatusCode;
use uv_reqwest_middleware::ClientBuilder;
use uv_reqwest_retry::{RetryTransientMiddleware, policies::ExponentialBackoff};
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

#[tokio::test]
async fn assert_retry_on_incomplete_message() {
    // Following the HTTP/1.1 specification (https://en.wikipedia.org/wiki/HTTP_message_body) a valid response contains:
    // - status line
    // - headers
    // - empty line
    // - optional message body
    //
    // After a few tries we have noticed that:
    // - "message_that_makes_no_sense" triggers a hyper::ParseError because the format is completely wrong
    // - "HTTP/1.1" triggers a hyper::IncompleteMessage because the format is correct until that point but misses mandatory parts
    let incomplete_message = "HTTP/1.1";
    let complete_message = "HTTP/1.1 200 OK\r\n\r\n";

    // create a SimpleServer that returns the correct response after 3 attempts.
    // the first 3 attempts are incomplete http response and internally they result in a [`hyper::Error(IncompleteMessage)`] error.
    let simple_server = SimpleServer::new(
        "127.0.0.1",
        None,
        vec![
            incomplete_message.to_string(),
            incomplete_message.to_string(),
            incomplete_message.to_string(),
            complete_message.to_string(),
        ],
    )
    .await
    .expect("Error when creating a simple server");

    let uri = simple_server.uri();

    tokio::spawn(simple_server.start());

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
        .get(format!("{uri}/foo"))
        .timeout(std::time::Duration::from_millis(100))
        .send()
        .await
        .expect("call failed");

    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn assert_retry_on_hyper_canceled() {
    let counter = Arc::new(AtomicI8::new(0));
    let mut simple_server = SimpleServer::new("127.0.0.1", None, vec![])
        .await
        .expect("Error when creating a simple server");
    simple_server.set_custom_handler(move |mut stream| {
        let counter = counter.clone();
        async move {
            let mut buffer = Vec::new();
            stream.read_buf(&mut buffer).await.unwrap();
            if counter.fetch_add(1, Ordering::SeqCst) > 1 {
                // This triggers hyper:Error(Canceled).
                let _res = stream
                    .into_std()
                    .unwrap()
                    .shutdown(std::net::Shutdown::Both);
            } else {
                let _res = stream.write("HTTP/1.1 200 OK\r\n\r\n".as_bytes()).await;
            }
            Ok(())
        }
        .boxed()
    });

    let uri = simple_server.uri();

    tokio::spawn(simple_server.start());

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
        .get(format!("{uri}/foo"))
        .timeout(std::time::Duration::from_millis(100))
        .send()
        .await
        .expect("call failed");

    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn assert_retry_on_connection_reset_by_peer() {
    let counter = Arc::new(AtomicI8::new(0));
    let mut simple_server = SimpleServer::new("127.0.0.1", None, vec![])
        .await
        .expect("Error when creating a simple server");
    simple_server.set_custom_handler(move |mut stream| {
        let counter = counter.clone();
        async move {
            let mut buffer = Vec::new();
            stream.read_buf(&mut buffer).await.unwrap();
            if counter.fetch_add(1, Ordering::SeqCst) > 1 {
                // This triggers hyper:Error(Io, io::Error(ConnectionReset)).
                drop(stream);
            } else {
                let _res = stream.write("HTTP/1.1 200 OK\r\n\r\n".as_bytes()).await;
            }
            Ok(())
        }
        .boxed()
    });

    let uri = simple_server.uri();

    tokio::spawn(simple_server.start());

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
        .get(format!("{uri}/foo"))
        .timeout(std::time::Duration::from_millis(100))
        .send()
        .await
        .expect("call failed");

    assert_eq!(resp.status(), 200);
}
