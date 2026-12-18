use anyhow::{Context, Result};
use http::header::{
    ACCEPT_RANGES, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, ETAG, IF_NONE_MATCH, LOCATION,
    RANGE,
};
use http::{Extensions, StatusCode};
use serde_json::json;
use test_case::test_case;
use tokio::sync::Semaphore;
use wiremock::matchers::{any, basic_auth, header, header_exists, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use uv_auth::Credentials;
use uv_cache::Cache;
use uv_client::{
    BaseClientBuilder, MetadataFormat, MetadataRangeRequest, OwnedArchive, RegistryClient,
    RegistryClientBuilder,
};
use uv_distribution_types::{
    BuiltDist, Index, IndexCapabilities, IndexFormat, IndexLocations, IndexMetadataRef, IndexUrl,
    RegistryBuiltDist, RegistryBuiltWheel,
};
use uv_git::GitResolver;
use uv_redacted::SafeUrl;

use super::remote_metadata::{wheel, wheel_range_response};

struct Listing {
    builder: BaseClientBuilder<'static>,
    client: RegistryClient,
    index: IndexUrl,
    index_server: MockServer,
    storage: MockServer,
    cache: Cache,
    foreign: MockServer,
    wheel: RegistryBuiltWheel,
}

impl Listing {
    async fn fetch_artifact(&self, url: SafeUrl) -> Result<StatusCode> {
        let client = self.client.artifact_client(Some(&self.index), &url);
        Ok(client.uncached().get(url).send().await?.status())
    }
}

/// Resolve a redirected listing with credentials in Location, then construct a
/// separate installer using the same invocation's credential cache.
async fn resolve_listing(sidecar: bool) -> Result<Listing> {
    let index_server = MockServer::start().await;
    let storage = MockServer::start().await;
    let foreign = MockServer::start().await;
    let index: IndexUrl = format!("http://source:password@{}", index_server.address()).parse()?;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            LOCATION,
            format!("http://download:token@{}/listing/", storage.address()),
        ))
        .expect(1)
        .mount(&index_server)
        .await;
    let body = json!({
        "files": [
            {
                "filename": "ok-1.0.0-py3-none-any.whl",
                "url": "wheel?version=1#sha256=abc",
                "hashes": {},
                "core-metadata": sidecar,
            },
            {
                "filename": "ok-1.0.0.tar.gz",
                "url": format!("{}/source", foreign.uri()),
                "hashes": {},
            },
        ],
    });
    Mock::given(path("/listing/"))
        .and(basic_auth("download", "token"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(CACHE_CONTROL, "no-cache")
                .insert_header(ETAG, r#""listing""#)
                .set_body_raw(body.to_string(), "application/vnd.pypi.simple.v1+json"),
        )
        .expect(1)
        .mount(&storage)
        .await;
    for server in [&storage, &foreign] {
        Mock::given(any())
            .respond_with(ResponseTemplate::new(401))
            .with_priority(10)
            .mount(server)
            .await;
    }

    let cache = Cache::temp()?.init().await?;
    let builder =
        BaseClientBuilder::default().metadata_range_request(MetadataRangeRequest::Require);
    let resolver = RegistryClientBuilder::new(builder.clone(), cache.clone()).build()?;
    let wheel = listed_wheel(&resolver, &index).await?;
    let client = RegistryClientBuilder::new(builder.clone(), cache.clone())
        .index_locations(indexes(std::slice::from_ref(&index))?)
        .build()?;
    Ok(Listing {
        builder,
        client,
        index,
        index_server,
        storage,
        cache,
        foreign,
        wheel,
    })
}

fn indexes(urls: &[IndexUrl]) -> Result<IndexLocations> {
    Ok(IndexLocations::new(
        urls.iter()
            .cloned()
            .map(Index::from_extra_index_url)
            .collect(),
        vec![],
        vec![],
        false,
    )?)
}

async fn listed_wheel(resolver: &RegistryClient, index: &IndexUrl) -> Result<RegistryBuiltWheel> {
    let name = "ok".parse()?;
    let results = resolver
        .simple_detail(
            &name,
            Some(IndexMetadataRef {
                url: index,
                format: IndexFormat::Simple,
            }),
            &IndexCapabilities::default(),
            &Semaphore::new(1),
        )
        .await?;
    let (_, MetadataFormat::Simple(archive)) = results.first().context("missing listing")? else {
        anyhow::bail!("expected a Simple API listing");
    };
    let (_, file) = OwnedArchive::deserialize(archive)
        .into_iter()
        .flat_map(|version| version.files.all(&name))
        .find(|(_, file)| file.filename.ends_with(".whl"))
        .context("missing wheel")?;
    Ok(RegistryBuiltWheel {
        // Installation from a lockfile sees the registry URL without its credentials.
        index: index.without_credentials().as_str().parse()?,
        filename: file.filename.parse()?,
        file: Box::new(file.assume_canonical()),
        size_is_authoritative: false,
    })
}

#[test_case(true; "PEP 658 sidecar")]
#[test_case(false; "HEAD and ranged GET")]
#[tokio::test]
async fn advertised_metadata_can_be_read_after_an_artifact_challenge(sidecar: bool) -> Result<()> {
    let listing = resolve_listing(sidecar).await?;
    if sidecar {
        Mock::given(path("/listing/wheel.metadata"))
            .and(query_param("version", "1"))
            .and(basic_auth("download", "token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("Metadata-Version: 2.3\nName: ok\nVersion: 1.0.0\n\n"),
            )
            .expect(1)
            .mount(&listing.storage)
            .await;
    } else {
        let bytes = wheel()?;
        Mock::given(method("HEAD"))
            .and(path("/listing/wheel"))
            .and(basic_auth("download", "token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(ACCEPT_RANGES, "bytes")
                    .insert_header(CONTENT_LENGTH, bytes.len().to_string()),
            )
            .expect(1)
            .mount(&listing.storage)
            .await;
        Mock::given(method("GET"))
            .and(path("/listing/wheel"))
            .and(header_exists(RANGE))
            .and(basic_auth("download", "token"))
            .respond_with(move |req: &Request| wheel_range_response(req, &bytes))
            .expect(1)
            .mount(&listing.storage)
            .await;
    }
    let dist = BuiltDist::Registry(RegistryBuiltDist {
        wheels: vec![listing.wheel],
        best_wheel_index: 0,
        sdist: None,
    });
    let metadata = listing
        .client
        .wheel_metadata(
            &dist,
            &GitResolver::default(),
            &IndexCapabilities::default(),
            None,
        )
        .await?;
    assert_eq!(metadata.version.to_string(), "1.0.0");
    let requests = listing
        .storage
        .received_requests()
        .await
        .context("recorded storage requests")?;
    let authorization = requests
        .iter()
        .filter(|req| req.url.path() != "/listing/")
        .map(|req| req.headers.contains_key(AUTHORIZATION))
        .collect::<Vec<_>>();
    assert_eq!(
        authorization.as_slice(),
        if sidecar {
            &[false, true][..]
        } else {
            &[false, true, false, true]
        }
    );
    Ok(())
}

#[test_case("/listing/wheel?version=2"; "a different query")]
#[test_case("/listing/another?version=1"; "a different path")]
#[test_case("/listing/wheel.metadata?version=1"; "an unadvertised sidecar")]
#[tokio::test]
async fn listing_authorizes_exact_file_urls(path: &str) -> Result<()> {
    let listing = resolve_listing(false).await?;
    Mock::given(basic_auth("download", "token"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&listing.storage)
        .await;
    let url = SafeUrl::parse(&listing.storage.uri())?.join(path)?;
    assert_eq!(listing.fetch_artifact(url).await?, StatusCode::UNAUTHORIZED);
    Ok(())
}

#[tokio::test]
async fn listing_grant_requires_the_initiating_index_even_when_extensions_are_reused() -> Result<()>
{
    let listing = resolve_listing(false).await?;
    Mock::given(path("/listing/wheel"))
        .and(basic_auth("download", "token"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&listing.storage)
        .await;
    let url = listing.wheel.file.location.to_url()?;
    let mut account = listing.index.url().clone();
    account
        .set_username("other")
        .ok()
        .context("HTTP index URL")?;
    let other = account.as_str().parse()?;
    let mut extensions = Extensions::new();
    for (source, expected) in [
        (Some(&listing.index), StatusCode::OK),
        (None, StatusCode::UNAUTHORIZED),
        (Some(&other), StatusCode::UNAUTHORIZED),
    ] {
        let client = listing.client.artifact_client(source, &url);
        let client = client.uncached().middleware_client();
        let request = client.get(url.as_str()).build()?;
        let response = client
            .execute_with_extensions(request, &mut extensions)
            .await?;
        assert_eq!(response.status(), expected);
    }
    Ok(())
}

#[tokio::test]
async fn listing_cannot_authorize_another_origin_or_an_artifact_redirect() -> Result<()> {
    let listing = resolve_listing(false).await?;
    Mock::given(header_exists(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&listing.foreign)
        .await;
    let foreign = SafeUrl::parse(&listing.foreign.uri())?.join("/source")?;
    assert_eq!(
        listing.fetch_artifact(foreign).await?,
        StatusCode::UNAUTHORIZED
    );

    Mock::given(path("/listing/wheel"))
        .and(basic_auth("download", "token"))
        .respond_with(ResponseTemplate::new(302).insert_header(LOCATION, "/elsewhere"))
        .expect(1)
        .mount(&listing.storage)
        .await;
    Mock::given(path("/elsewhere"))
        .and(header_exists(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&listing.storage)
        .await;
    let url = listing.wheel.file.location.to_url()?;
    assert_eq!(listing.fetch_artifact(url).await?, StatusCode::UNAUTHORIZED);
    Ok(())
}

#[tokio::test]
async fn destination_credentials_take_precedence_over_listing_credentials() -> Result<()> {
    let listing = resolve_listing(false).await?;
    listing.builder.store_credentials(
        &SafeUrl::parse(&listing.storage.uri())?.join("/other")?,
        Credentials::basic(Some("local".into()), Some("password".into())),
    );
    Mock::given(path("/listing/wheel"))
        .and(basic_auth("local", "password"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&listing.storage)
        .await;
    let url = listing.wheel.file.location.to_url()?;
    assert_eq!(listing.fetch_artifact(url).await?, StatusCode::OK);
    Ok(())
}

/// Two accounts can return the same `ETag` for different links. A 304 using the
/// second account's credential cannot authorize the first account's files.
#[tokio::test]
async fn revalidated_listing_authorizes_only_fresh_links() -> Result<()> {
    let listing = resolve_listing(false).await?;
    listing.index_server.verify().await;
    listing.index_server.reset().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            LOCATION,
            format!(
                "http://another:account@{}/listing/",
                listing.storage.address()
            ),
        ))
        .expect(2)
        .mount(&listing.index_server)
        .await;
    Mock::given(path("/listing/"))
        .and(basic_auth("another", "account"))
        .and(header(IF_NONE_MATCH, r#""listing""#))
        .respond_with(ResponseTemplate::new(304).insert_header(ETAG, r#""listing""#))
        .expect(1)
        .mount(&listing.storage)
        .await;
    let filename = "ok-2.0.0-py3-none-any.whl";
    Mock::given(path("/listing/"))
        .and(basic_auth("another", "account"))
        .and(|req: &Request| !req.headers.contains_key(IF_NONE_MATCH))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(r#"<a href="{filename}">{filename}</a>"#),
            "text/html",
        ))
        .expect(1)
        .mount(&listing.storage)
        .await;
    // A new invocation shares the HTTP cache but starts with no grants.
    let client = RegistryClientBuilder::new(BaseClientBuilder::default(), listing.cache).build()?;
    let wheel = listed_wheel(&client, &listing.index).await?;
    assert_eq!(wheel.filename.to_string(), filename);
    let grants = client
        .credentials_cache()
        .artifact_grants()
        .context("live listing")?;
    assert!(
        grants
            .get(listing.index.url(), &wheel.file.location.to_url()?)
            .is_some()
    );
    assert!(
        grants
            .get(listing.index.url(), &listing.wheel.file.location.to_url()?)
            .is_none()
    );
    Ok(())
}

/// Restore a lockfile's index identity only from the installer's declared indexes.
#[tokio::test]
async fn redacted_source_requires_a_unique_configured_account() -> Result<()> {
    let listing = resolve_listing(false).await?;
    Mock::given(path("/listing/wheel"))
        .and(basic_auth("download", "token"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&listing.storage)
        .await;
    let redacted = &listing.wheel.index;
    let url = listing.wheel.file.location.to_url()?;
    for (config, expected) in [
        (indexes(&[])?, StatusCode::UNAUTHORIZED),
        (
            indexes(std::slice::from_ref(&listing.index))?,
            StatusCode::OK,
        ),
        (
            indexes(&[redacted.clone(), listing.index.clone()])?,
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let installer = RegistryClientBuilder::new(listing.builder.clone(), listing.cache.clone())
            .index_locations(config)
            .build()?;
        let client = installer.artifact_client(Some(redacted), &url);
        let response = client.uncached().get(url.clone()).send().await?;
        assert_eq!(
            response.status(),
            expected,
            "{:?}",
            installer.index_locations()
        );
    }
    Ok(())
}
