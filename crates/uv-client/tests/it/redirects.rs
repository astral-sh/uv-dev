use std::io;

use anyhow::{Context, Result};
use http::StatusCode;
use http::header::{AUTHORIZATION, LOCATION, REFERER};
use test_case::test_case;
use uv_auth::{AuthPolicy, Credentials};
use uv_cache::Cache;
use uv_client::{AuthIntegration, BaseClientBuilder, RegistryClientBuilder, RetryState};
use uv_distribution_types::{Index, IndexLocations};
use uv_redacted::SafeUrl;
use uv_reqwest::Body;
use uv_reqwest_middleware::Error as MiddlewareError;
use uv_reqwest_retry::{RetryCount, RetryError};
use wiremock::matchers::{basic_auth, body_string, method, path, query_param};
use wiremock::{Match as _, Mock, MockServer, Request, ResponseTemplate};

/// A registry follows a private index's redirect to an artifact host with its own credentials.
/// Both servers spend a retry, leaving none for a later body failure. Only the artifact
/// server is revisited on its challenge and transient failure.
#[tokio::test]
async fn registry_retry_and_challenge_belong_to_their_destination() -> Result<()> {
    let index = MockServer::start().await;
    let artifacts = MockServer::start().await;
    Mock::given(basic_auth("index", "secret"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .up_to_n_times(1)
        .mount(&index)
        .await;
    Mock::given(method("GET"))
        .and(basic_auth("index", "secret"))
        .respond_with(ResponseTemplate::new(302).insert_header(LOCATION, artifacts.uri()))
        .expect(1)
        .mount(&index)
        .await;
    Mock::given(|request: &Request| !request.headers.contains_key(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(401))
        .expect(2)
        .mount(&artifacts)
        .await;
    Mock::given(basic_auth("artifacts", "token"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .up_to_n_times(1)
        .mount(&artifacts)
        .await;
    Mock::given(basic_auth("artifacts", "token"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Encoding", "gzip")
                .set_body_bytes(b"broken gzip stream"),
        )
        .expect(1)
        .mount(&artifacts)
        .await;

    let builder = BaseClientBuilder::default().retries(2).no_retry_delay(true);
    // A file outside the simple index can challenge for that index's credentials.
    let simple = format!("{}/simple", artifacts.uri());
    let artifact_index = Index::from_index_url(simple.parse()?);
    builder.store_credentials(
        &SafeUrl::parse(&simple)?,
        Credentials::basic(Some("artifacts".into()), Some("token".into())),
    );
    let policy = builder.retry_policy();
    let shared = builder.clone().no_redirect().build()?;
    let registry = RegistryClientBuilder::new(builder, Cache::temp()?)
        .index_locations(IndexLocations::new(
            vec![artifact_index],
            vec![],
            vec![],
            false,
        )?)
        .wrap_existing(&shared)?;
    let url = SafeUrl::parse(&format!(
        "http://index:secret@{}/simple/?signature=private",
        index.address(),
    ))?;
    let mut retries = RetryState::start(policy, url.clone());
    let response = retries
        .send(registry.uncached_client().get(url.clone()))
        .await?;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .extensions()
            .get::<RetryCount>()
            .copied()
            .map(RetryCount::value),
        Some(2),
    );
    let body_error = response.bytes().await.expect_err("invalid gzip");
    assert!(
        RetryState::start(policy, url)
            .should_retry(&body_error, 0)
            .is_some()
    );
    assert!(retries.should_retry(&body_error, 0).is_none());

    for request in artifacts
        .received_requests()
        .await
        .context("recorded artifact requests")?
    {
        assert!(
            !request.headers.contains_key(REFERER),
            "artifact request exposed the signed index URL"
        );
    }
    Ok(())
}

/// Sharing a pool and a credential cache with a registry must not enable authentication
/// to arbitrary redirect destinations on a general-purpose client.
#[tokio::test]
async fn redirect_authentication_is_scoped_to_the_registry_client() -> Result<()> {
    let index = MockServer::start().await;
    let artifacts = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header(LOCATION, artifacts.uri()))
        .expect(2)
        .mount(&index)
        .await;
    Mock::given(basic_auth("artifacts", "token"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&artifacts)
        .await;
    Mock::given(|request: &Request| !request.headers.contains_key(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&artifacts)
        .await;

    let builder = BaseClientBuilder::default();
    builder.store_credentials(
        &SafeUrl::parse(&artifacts.uri())?,
        Credentials::basic(Some("artifacts".into()), Some("token".into())),
    );
    let shared = builder.build()?;
    let registry = RegistryClientBuilder::new(builder, Cache::temp()?).wrap_existing(&shared)?;
    let url = SafeUrl::parse(&index.uri())?;
    assert_eq!(
        registry
            .uncached_client()
            .get(url.clone())
            .send()
            .await?
            .status(),
        StatusCode::OK,
    );
    assert_eq!(
        shared.get(url).send().await?.status(),
        StatusCode::UNAUTHORIZED
    );
    Ok(())
}

/// The index spends one retry. The registry can retry a dropped connection to storage
/// only if it has budget left. Its error keeps the original transport failure as its cause.
#[test_case(1; "all retries used at index")]
#[test_case(2; "one retry left for storage")]
#[tokio::test]
async fn registry_retries_span_redirects(budget: u32) -> Result<()> {
    let storage = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/file"))
        .respond_with_err(|_: &Request| io::Error::from(io::ErrorKind::ConnectionReset))
        .expect(u64::from(budget))
        .mount(&storage)
        .await;
    let index = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .up_to_n_times(1)
        .mount(&index)
        .await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(302).insert_header(LOCATION, format!("{}/file", storage.uri())),
        )
        .expect(1)
        .mount(&index)
        .await;

    let builder = BaseClientBuilder::default()
        .retries(budget)
        .no_retry_delay(true);
    let registry = RegistryClientBuilder::new(builder, Cache::temp()?).build()?;
    let request = registry
        .uncached_client()
        .get(SafeUrl::parse(&index.uri())?);
    let err = request.send().await.expect_err("peer disconnected");
    let MiddlewareError::Middleware(error) = err else {
        anyhow::bail!("expected a retry count, got {err}");
    };
    let error = error.downcast::<RetryError>()?;
    let RetryError::WithRetries {
        retries,
        err: MiddlewareError::Reqwest(cause),
    } = error
    else {
        anyhow::bail!("expected retries with the transport error as source, got {error}");
    };
    assert!(cause.is_request());
    assert_eq!(retries, budget);
    Ok(())
}

#[test_case(301)]
#[test_case(302)]
#[test_case(303)]
#[test_case(307)]
#[test_case(308)]
#[tokio::test]
async fn registry_head_uses_download_url(status: u16) -> Result<()> {
    let index = MockServer::start().await;
    let files = MockServer::start().await;
    Mock::given(method("HEAD"))
        .respond_with(ResponseTemplate::new(status).insert_header(
            LOCATION,
            format!(
                "http://download:token@{}/wheel?signature=HEAD",
                files.address()
            ),
        ))
        .expect(1)
        .mount(&index)
        .await;
    Mock::given(method("HEAD"))
        .and(path("/wheel"))
        .and(query_param("signature", "HEAD"))
        .and(basic_auth("download", "token"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&files)
        .await;

    let registry =
        RegistryClientBuilder::new(BaseClientBuilder::default(), Cache::temp()?).build()?;
    registry
        .uncached_client()
        .middleware_client()
        .head(index.uri())
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// A redirect cannot supply credentials to an index whose policy is `never`.
#[tokio::test]
async fn anonymous_index_ignores_redirect_credentials() -> Result<()> {
    let anonymous = MockServer::start().await;
    let artifacts = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            LOCATION,
            format!("http://download:token@{}/", anonymous.address()),
        ))
        .mount(&artifacts)
        .await;
    Mock::given(|request: &Request| !request.headers.contains_key(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&anonymous)
        .await;

    let index = Index {
        authenticate: AuthPolicy::Never,
        ..Index::from_index_url(anonymous.uri().parse()?)
    };
    let registry = RegistryClientBuilder::new(BaseClientBuilder::default(), Cache::temp()?)
        .index_locations(IndexLocations::new(vec![index], vec![], vec![], false)?)
        .build()?;
    registry
        .uncached_client()
        .get(SafeUrl::parse(&artifacts.uri())?)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// The publisher owns upload retries and can rebuild a stream from disk. It
/// needs the server's original response even when application retries are enabled.
#[tokio::test]
async fn streaming_upload_receives_first_response() -> Result<()> {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(basic_auth("publisher", "secret"))
        .and(body_string("package"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .expect(1)
        .mount(&server)
        .await;

    let client = BaseClientBuilder::default()
        .no_redirect()
        .auth_integration(AuthIntegration::OnlyAuthenticated)
        .retries(1)
        .no_retry_delay(true)
        .build()?;
    let stream = futures::stream::once(async { Ok::<_, std::io::Error>("package") });
    let response = client
        .post(SafeUrl::parse(&server.uri())?)
        .basic_auth("publisher", Some("secret"))
        .body(Body::wrap_stream(stream))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.text().await?, "unavailable");
    Ok(())
}

/// A username on a redirected URL is insufficient to select a password
/// belonging to another index on the same host.
#[test_case("/tenant/private/file", "secret"; "matching index")]
#[test_case("/tenant/public/file", ""; "sibling index")]
#[test_case("/tenant//private/file", ""; "distinct path with empty segment")]
#[tokio::test]
async fn redirected_username_uses_matching_index_password(
    pathname: &str,
    password: &str,
) -> Result<()> {
    let artifacts = MockServer::start().await;
    let index = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            LOCATION,
            format!("http://redirect-test-user@{}{pathname}", index.address()),
        ))
        .mount(&artifacts)
        .await;
    Mock::given(path(pathname))
        .and(basic_auth("redirect-test-user", password))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&index)
        .await;

    let private = Index::from_index_url(
        format!(
            "http://redirect-test-user:secret@{}/tenant/private/simple/",
            index.address()
        )
        .parse()?,
    );
    let registry = RegistryClientBuilder::new(BaseClientBuilder::default(), Cache::temp()?)
        .index_locations(IndexLocations::new(vec![private], vec![], vec![], false)?)
        .build()?;
    registry
        .uncached_client()
        .get(SafeUrl::parse(&artifacts.uri())?)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Intermediate {
    WithinFeed,
    NestedIndex,
    OtherOrigin,
    OtherAccount,
}

/// A feed can use its account to answer a challenge at a UUID-based alias.
/// An intermediate redirect can end the chain's access to that account.
#[test_case(Intermediate::WithinFeed)]
#[test_case(Intermediate::NestedIndex)]
#[test_case(Intermediate::OtherOrigin)]
#[test_case(Intermediate::OtherAccount)]
#[tokio::test]
async fn alias_challenge_after_intermediate_redirect(hop: Intermediate) -> Result<()> {
    let feed = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    let (via, host) = match hop {
        Intermediate::WithinFeed => (format!("{}/feed/via", feed.uri()), &feed),
        Intermediate::NestedIndex => (format!("{}/feed/sibling/via", feed.uri()), &feed),
        Intermediate::OtherOrigin => (format!("{}/via", elsewhere.uri()), &elsewhere),
        Intermediate::OtherAccount => (
            format!("http://guest:token@{}/feed/via", feed.address()),
            &feed,
        ),
    };
    Mock::given(path("/feed/simple/pkg/"))
        .and(basic_auth("owner", "secret"))
        .respond_with(ResponseTemplate::new(302).insert_header(LOCATION, via.as_str()))
        .mount(&feed)
        .await;
    Mock::given(path(SafeUrl::parse(&via)?.path()))
        .and(move |request: &Request| match hop {
            Intermediate::WithinFeed => basic_auth("owner", "secret").matches(request),
            Intermediate::OtherAccount => basic_auth("guest", "token").matches(request),
            Intermediate::NestedIndex | Intermediate::OtherOrigin => {
                !request.headers.contains_key(AUTHORIZATION)
            }
        })
        .respond_with(
            ResponseTemplate::new(302).insert_header(LOCATION, format!("{}/uuid/pkg/", feed.uri())),
        )
        .expect(1)
        .mount(host)
        .await;

    let eligible = matches!(hop, Intermediate::WithinFeed);
    Mock::given(path("/uuid/pkg/"))
        .and(|request: &Request| !request.headers.contains_key(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&feed)
        .await;
    Mock::given(path("/uuid/pkg/"))
        .and(basic_auth("owner", "secret"))
        .respond_with(ResponseTemplate::new(200))
        .expect(u64::from(eligible))
        .mount(&feed)
        .await;

    let source = format!("http://owner:secret@{}/feed/simple/", feed.address());
    let root = SafeUrl::parse(&source)?;
    let feed_index = Index::from_index_url(source.parse()?);
    let sibling =
        Index::from_extra_index_url(format!("{}/feed/sibling/simple/", feed.uri()).parse()?);
    let registry = RegistryClientBuilder::new(BaseClientBuilder::default(), Cache::temp()?)
        .index_locations(IndexLocations::new(
            vec![feed_index, sibling],
            vec![],
            vec![],
            false,
        )?)
        .build()?;
    let response = registry
        .uncached_client()
        .get(root.join("pkg/")?)
        .send()
        .await?;
    assert_eq!(
        response.status(),
        if eligible {
            StatusCode::OK
        } else {
            StatusCode::UNAUTHORIZED
        }
    );
    Ok(())
}
