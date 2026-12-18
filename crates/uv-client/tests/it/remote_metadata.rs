use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result};
use async_zip::base::read::mem::ZipFileReader;
use async_zip::base::write::ZipFileWriter;
use async_zip::error::ZipError;
use async_zip::{Compression, ZipEntryBuilder};
use test_case::test_case;
use uv_reqwest::Method;
use uv_reqwest::header::{
    ACCEPT_RANGES, AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, HeaderName, LOCATION, RANGE,
};
use wiremock::matchers::{basic_auth, header_exists, header_regex, method, path, query_param};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use uv_cache::Cache;
use uv_client::{BaseClientBuilder, MetadataRangeRequest, RegistryClientBuilder};
use uv_distribution_filename::WheelFilename;
use uv_distribution_types::{
    BuiltDist, CanonicalFileLocation, DirectUrlBuiltDist, File, IndexCapabilities, IndexUrl,
    RegistryBuiltDist, RegistryBuiltWheel,
};
use uv_git::GitResolver;
use uv_pep508::VerbatimUrl;
use uv_pypi_types::HashDigests;
use uv_redacted::SafeUrl;

#[tokio::test]
async fn remote_metadata_with_and_without_cache() -> Result<()> {
    let server = MockServer::start().await;
    let wheel = fs_err::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/links/ok-1.0.0-py3-none-any.whl"),
    )?;
    Mock::given(method("GET"))
        .and(path("/ok-1.0.0-py3-none-any.whl"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(wheel, "application/octet-stream"))
        .mount(&server)
        .await;

    let cache = Cache::temp()?.init().await?;
    let client = RegistryClientBuilder::new(BaseClientBuilder::default(), cache).build()?;

    // The first run is without cache (the tempdir is empty), the second has the cache from the
    // first run.
    for _ in 0..2 {
        let url = format!("{}/ok-1.0.0-py3-none-any.whl", server.uri());
        let filename = WheelFilename::from_str("ok-1.0.0-py3-none-any.whl")?;
        let dist = BuiltDist::DirectUrl(DirectUrlBuiltDist {
            filename,
            location: Box::new(SafeUrl::parse(&url)?),
            url: VerbatimUrl::from_str(&url)?,
            size: None,
        });
        let resolver = GitResolver::default();
        let capabilities = IndexCapabilities::default();
        let metadata = client
            .wheel_metadata(&dist, &resolver, &capabilities, None)
            .await?;
        assert_eq!(metadata.version.to_string(), "1.0.0");
    }

    Ok(())
}

#[tokio::test]
async fn remote_metadata_requires_range_requests() -> Result<()> {
    let server = MockServer::start().await;
    let wheel = fs_err::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/links/ok-1.0.0-py3-none-any.whl"),
    )?;
    Mock::given(method("GET"))
        .and(path("/ok-1.0.0-py3-none-any.whl"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(wheel, "application/octet-stream"))
        .mount(&server)
        .await;

    let cache = Cache::temp()?.init().await?;
    let client = RegistryClientBuilder::new(
        BaseClientBuilder::default().metadata_range_request(MetadataRangeRequest::Require),
        cache,
    )
    .build()?;

    let url = format!("{}/ok-1.0.0-py3-none-any.whl", server.uri());
    let filename = WheelFilename::from_str("ok-1.0.0-py3-none-any.whl")?;
    let dist = BuiltDist::DirectUrl(DirectUrlBuiltDist {
        filename,
        location: Box::new(SafeUrl::parse(&url)?),
        url: VerbatimUrl::from_str(&url)?,
        size: None,
    });
    let resolver = GitResolver::default();
    let capabilities = IndexCapabilities::default();
    let error = client
        .wheel_metadata(&dist, &resolver, &capabilities, None)
        .await
        .expect_err("range requests should be required");

    insta::assert_snapshot!(
        error.to_string().replace(&server.uri(), "[HOST]"),
        @"Wheel metadata range requests are required, but not supported for: [HOST]/ok-1.0.0-py3-none-any.whl"
    );

    Ok(())
}

/// Covers same-origin redirect semantics and credential propagation.
#[tokio::test]
async fn remote_metadata_redirect_same_origin() -> Result<()> {
    let server = MockServer::start().await;
    let wheel = wheel()?;
    let wheel_len = wheel.len();

    // The initial metadata probe should authenticate to the source and receive a redirect.
    Mock::given(method("HEAD"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .respond_with(
            ResponseTemplate::new(303)
                .insert_header(LOCATION, format!("{}/head-wheel", server.uri())),
        )
        .expect(1)
        .named("HEAD request to the redirecting wheel URL")
        .mount(&server)
        .await;
    // The range reader should retry the source with an authenticated range request.
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(
            ResponseTemplate::new(303)
                .insert_header(LOCATION, format!("{}/head-wheel", server.uri())),
        )
        .expect(1)
        .named("ranged GET request to the redirecting wheel URL")
        .mount(&server)
        .await;
    // The redirected `HEAD` request should retain credentials on the same origin.
    Mock::given(method("HEAD"))
        .and(path("/head-wheel"))
        .and(basic_auth("source-user", "source-password"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, wheel_len.to_string()),
        )
        .expect(1)
        .named("HEAD request to the same-origin redirect target")
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/head-wheel"))
        .and(basic_auth("source-user", "source-password"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(move |request: &Request| wheel_range_response(request, &wheel))
        .expect(1)
        .named("ranged GET request to the same-origin redirect target")
        .mount(&server)
        .await;

    assert_wheel_metadata_readable(&server, MetadataRangeRequest::Require).await?;

    Ok(())
}

/// Models registries that redirect wheels to another artifact origin, such as Azure Artifacts
/// redirecting to `vsblob.vsassets.io` or Gemfury and pypicloud redirecting to Amazon S3. The source
/// `Authorization` header must not be forwarded to the artifact host.
#[tokio::test]
async fn remote_metadata_redirect_cross_origin() -> Result<()> {
    let source_server = MockServer::start().await;
    let target_server = MockServer::start().await;
    let wheel = wheel()?;
    let wheel_len = wheel.len();
    let target = format!("{}/head-wheel", target_server.uri());

    // The initial metadata probe should authenticate to the source and receive a redirect.
    Mock::given(method("HEAD"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .respond_with(ResponseTemplate::new(303).insert_header(LOCATION, target.clone()))
        .expect(1)
        .named("HEAD request to the redirecting wheel URL")
        .mount(&source_server)
        .await;
    // The range reader should retry the source with an authenticated range request.
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(ResponseTemplate::new(303).insert_header(LOCATION, target))
        .expect(1)
        .named("ranged GET request to the redirecting wheel URL")
        .mount(&source_server)
        .await;
    // The redirected `HEAD` request should omit the source credentials on the new origin.
    Mock::given(method("HEAD"))
        .and(path("/head-wheel"))
        .and(header_missing(AUTHORIZATION))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, wheel_len.to_string()),
        )
        .expect(1)
        .named("unauthenticated HEAD request to the cross-origin redirect target")
        .mount(&target_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/head-wheel"))
        .and(header_missing(AUTHORIZATION))
        .and(header_exists(RANGE.as_str()))
        .respond_with(move |request: &Request| wheel_range_response(request, &wheel))
        .expect(1)
        .named("unauthenticated ranged GET request to the cross-origin redirect target")
        .mount(&target_server)
        .await;

    assert_wheel_metadata_readable(&source_server, MetadataRangeRequest::Require).await?;

    Ok(())
}

/// Models registries that issue method-specific signed redirects, such as Gemfury and pypicloud
/// backed by Amazon S3 (astral-sh/uv#2025 and astral-sh/uv#3255) and the public Microsoft package
/// feed backed by Azure Artifacts (astral-sh/uv#21347).
#[tokio::test]
async fn remote_metadata_redirect_method_specific_target() -> Result<()> {
    let source_server = MockServer::start().await;
    let target_server = MockServer::start().await;
    // A streaming scan must pass the payload to reach METADATA. Padding separates
    // METADATA from the central directory, so a range reader must seek twice.
    let mut writer = ZipFileWriter::new(Vec::new());
    writer
        .write_entry_whole(
            ZipEntryBuilder::new("ok/payload.bin".into(), Compression::Stored),
            &vec![0; 960 * 1024],
        )
        .await?;
    writer
        .write_entry_whole(
            ZipEntryBuilder::new("ok-1.0.0.dist-info/METADATA".into(), Compression::Stored),
            b"Metadata-Version: 2.1\nName: ok\nVersion: 1.0.0\n",
        )
        .await?;
    writer
        .write_entry_whole(
            ZipEntryBuilder::new("padding".into(), Compression::Stored),
            &vec![0; 64 * 1024],
        )
        .await?;
    let wheel = writer.close().await?;
    let wheel_len = wheel.len();
    let head_target = authenticated_url(
        &target_server.uri(),
        "/head-wheel?sig=head-only",
        "head-user",
        "head-password",
    )?;
    let get_target = authenticated_url(
        &target_server.uri(),
        "/get-wheel?sig=get-only",
        "get-user",
        "get-password",
    )?;

    // The initial authenticated probe should receive the signed `HEAD` target.
    Mock::given(method("HEAD"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .respond_with(ResponseTemplate::new(303).insert_header(LOCATION, head_target))
        .expect(1)
        .named("HEAD request to the redirecting wheel URL")
        .mount(&source_server)
        .await;
    // The authenticated range request should receive the distinct signed `GET` target.
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(ResponseTemplate::new(303).insert_header(LOCATION, get_target))
        .expect(2)
        .named("ranged GET request to the redirecting wheel URL")
        .mount(&source_server)
        .await;
    // The redirected probe should use the credentials embedded in the signed `HEAD` target.
    Mock::given(method("HEAD"))
        .and(path("/head-wheel"))
        .and(basic_auth("head-user", "head-password"))
        .and(query_param("sig", "head-only"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, wheel_len.to_string()),
        )
        .expect(1)
        .named("HEAD request to the method-specific HEAD redirect target")
        .mount(&target_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/get-wheel"))
        .and(basic_auth("get-user", "get-password"))
        .and(query_param("sig", "get-only"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(move |request: &Request| wheel_range_response(request, &wheel))
        .expect(2)
        .named("ranged GET request to the method-specific GET redirect target")
        .mount(&target_server)
        .await;
    // A `GET` request should not reuse the signed `HEAD` target.
    Mock::given(method("GET"))
        .and(path("/head-wheel"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .named("GET request must not reuse the HEAD redirect target")
        .mount(&target_server)
        .await;
    // A `HEAD` request should not reuse the signed `GET` target.
    Mock::given(method("HEAD"))
        .and(path("/get-wheel"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .named("HEAD request must not reuse the GET redirect target")
        .mount(&target_server)
        .await;

    assert_wheel_metadata_readable(&source_server, MetadataRangeRequest::Require).await?;

    let mut transferred = 0;
    for request in target_server
        .received_requests()
        .await
        .context("recorded storage requests")?
    {
        if request.method == Method::GET {
            let range = request.headers.get(RANGE).context("full wheel download")?;
            let (start, end) =
                parse_byte_range(range.to_str()?, wheel_len).context("invalid range")?;
            transferred += end - start + 1;
        }
    }
    assert!(
        transferred < wheel_len,
        "range requests transferred {transferred} bytes for a {wheel_len}-byte wheel"
    );
    Ok(())
}

/// Some servers support bounded ranges but reject suffix ranges. Wheel metadata should be read with
/// a bounded range request, without attempting a suffix range or streaming fallback.
#[tokio::test]
async fn remote_metadata_bounded_ranges() -> Result<()> {
    let server = MockServer::start().await;
    let wheel = wheel()?;
    // The initial `HEAD` response should advertise bounded range support and the artifact length.
    Mock::given(method("HEAD"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, wheel.len().to_string()),
        )
        .expect(1)
        .mount(&server)
        .await;
    // The metadata should be read with a bounded range request.
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(basic_auth("source-user", "source-password"))
        .and(header_regex(RANGE.as_str(), "^bytes=[0-9]+-[0-9]+$"))
        .respond_with(move |request: &Request| wheel_range_response(request, &wheel))
        .expect(1)
        .named("bounded range request")
        .mount(&server)
        .await;
    // A suffix range request should not be sent when bounded ranges are supported.
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(header_regex(RANGE.as_str(), "^bytes=-"))
        .respond_with(ResponseTemplate::new(416))
        .expect(0)
        .named("unsupported suffix range request")
        .mount(&server)
        .await;
    // A streaming fallback should not be needed when the bounded range request succeeds.
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(header_missing(RANGE))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .named("unnecessary streaming fallback")
        .mount(&server)
        .await;

    assert_wheel_metadata_readable(&server, MetadataRangeRequest::Require).await
}

#[tokio::test]
async fn remote_metadata_rejects_overflowing_zip64_size() -> Result<()> {
    let metadata_path = "ok-1.0.0.dist-info/METADATA";
    let mut writer = ZipFileWriter::new(Vec::new());
    writer
        .write_entry_whole(
            ZipEntryBuilder::new(metadata_path.into(), Compression::Stored),
            b"Metadata-Version: 2.1\nName: ok\nVersion: 1.0.0\n",
        )
        .await?;
    let mut wheel = writer.close().await?;

    // Add a ZIP64 compressed size to the central directory, leaving the real local header intact.
    let end = wheel.len() - 22;
    assert_eq!(&wheel[end..end + 4], b"PK\x05\x06");
    let directory = u32::from_le_bytes(wheel[end + 16..end + 20].try_into()?) as usize;
    let directory_size = u32::from_le_bytes(wheel[end + 12..end + 16].try_into()?);
    let extra = directory + 46 + metadata_path.len();
    assert_eq!(&wheel[directory..directory + 4], b"PK\x01\x02");
    assert_eq!(&wheel[directory + 30..directory + 32], &[0, 0]);
    assert_eq!(&wheel[directory + 46..extra], metadata_path.as_bytes());
    wheel[directory + 20..directory + 24].copy_from_slice(&u32::MAX.to_le_bytes());
    wheel[directory + 30..directory + 32].copy_from_slice(&12u16.to_le_bytes());
    wheel.splice(
        extra..extra,
        [1, 0, 8, 0].into_iter().chain(u64::MAX.to_le_bytes()),
    );
    let end = end + 12;
    wheel[end + 12..end + 16].copy_from_slice(&(directory_size + 12).to_le_bytes());

    let archive = ZipFileReader::new(wheel.clone()).await?;
    assert_eq!(archive.file().entries().len(), 1);
    assert_eq!(archive.file().entries()[0].compressed_size(), u64::MAX);

    let server = MockServer::start().await;
    Mock::given(method("HEAD"))
        .and(path("/artifact"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, wheel.len().to_string()),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/artifact"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(move |request: &Request| wheel_range_response(request, &wheel))
        .expect(1)
        .mount(&server)
        .await;

    let error = assert_wheel_metadata_readable(&server, MetadataRangeRequest::Require)
        .await
        .expect_err("the overflowing entry size should be rejected");
    let Some(ZipError::InvalidEntryDataRange) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ZipError>())
    else {
        return Err(error.context("expected an invalid ZIP entry data range"));
    };
    Ok(())
}

/// A wheel whose storage endpoint needs a streaming fallback must not disable
/// range reads for the next wheel from the same index.
#[test_case(200; "storage ignores Range")]
#[test_case(206; "malformed Content-Range")]
#[test_case(403; "signature rejects Range")]
#[tokio::test]
async fn remote_metadata_range_fallback_is_local_to_redirected_wheel(status: u16) -> Result<()> {
    let server = MockServer::start().await;
    let storage = MockServer::start().await;
    let first = wheel()?;
    let second_filename = "ok-2.0.0-py3-none-any.whl";
    let second = fs_err::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test/links")
            .join(second_filename),
    )?;

    Mock::given(path("/first"))
        .and(basic_auth("source-user", "source-password"))
        .respond_with(ResponseTemplate::new(303).insert_header(LOCATION, storage.uri()))
        .expect(3)
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(header_missing(AUTHORIZATION))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, first.len().to_string()),
        )
        .expect(1)
        .mount(&storage)
        .await;
    let mut rejected_range = ResponseTemplate::new(status).set_body_bytes(first.clone());
    if status == 206 {
        rejected_range = rejected_range.insert_header(CONTENT_RANGE, "bytes ?/invalid");
    }
    Mock::given(method("GET"))
        .and(header_missing(AUTHORIZATION))
        .and(header_exists(RANGE.as_str()))
        .respond_with(rejected_range)
        .expect(1)
        .mount(&storage)
        .await;
    Mock::given(method("GET"))
        .and(header_missing(AUTHORIZATION))
        .and(header_missing(RANGE))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(first))
        .expect(1)
        .mount(&storage)
        .await;

    Mock::given(method("HEAD"))
        .and(path("/second"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, second.len().to_string()),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/second"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(move |request: &Request| wheel_range_response(request, &second))
        .expect(1)
        .mount(&server)
        .await;

    let index = IndexUrl::from_str(&server.uri())?;
    let client =
        RegistryClientBuilder::new(BaseClientBuilder::default(), Cache::temp()?.init().await?)
            .build()?;
    let capabilities = IndexCapabilities::default();
    let git = GitResolver::default();
    let first_url = authenticated_url(&server.uri(), "/first", "source-user", "source-password")?;
    let first = registry_wheel(&index, "ok-1.0.0-py3-none-any.whl", &first_url)?;
    client
        .wheel_metadata(&first, &git, &capabilities, None)
        .await?;

    let second = registry_wheel(&index, second_filename, &format!("{}/second", server.uri()))?;
    client
        .wheel_metadata(&second, &git, &capabilities, None)
        .await?;
    Ok(())
}

/// A wheel advertised without PEP 658 metadata.
fn registry_wheel(index: &IndexUrl, filename: &str, url: &str) -> Result<BuiltDist> {
    let wheel = RegistryBuiltWheel {
        filename: WheelFilename::from_str(filename)?,
        file: Box::new(File {
            dist_info_metadata: None,
            filename: filename.into(),
            hashes: HashDigests::empty(),
            requires_python: None,
            size: None,
            upload_time_utc_ms: None,
            location: CanonicalFileLocation::from_lockfile(SafeUrl::parse(url)?.into()),
            yanked: None,
        }),
        index: index.clone(),
        size_is_authoritative: false,
    };
    Ok(BuiltDist::Registry(RegistryBuiltDist {
        wheels: vec![wheel],
        best_wheel_index: 0,
        sdist: None,
    }))
}

/// A storage error can reach the user through the range reader, I/O layer and ZIP reader.
#[tokio::test]
async fn remote_metadata_redirect_error_redacts_storage_url() -> Result<()> {
    let index = MockServer::start().await;
    let storage = MockServer::start().await;
    Mock::given(method("HEAD"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(ACCEPT_RANGES, "bytes")
                .insert_header(CONTENT_LENGTH, "65536"),
        )
        .mount(&index)
        .await;
    Mock::given(method("GET"))
        .and(header_exists(RANGE.as_str()))
        .respond_with(ResponseTemplate::new(302).insert_header(
            LOCATION,
            format!("{}/secret-path?sig=secret-token", storage.uri()),
        ))
        .expect(1)
        .mount(&index)
        .await;
    Mock::given(method("GET"))
        .and(path("/secret-path"))
        .and(header_exists(RANGE.as_str()))
        .and(header_missing(AUTHORIZATION))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&storage)
        .await;

    let error = assert_wheel_metadata_readable(&index, MetadataRangeRequest::Fallback)
        .await
        .expect_err("storage failure must reach the caller");
    let diagnostic = format!("{error:#}");
    assert!(
        diagnostic.contains("500") && diagnostic.contains(&storage.uri()),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains("secret-"), "{diagnostic}");
    Ok(())
}

#[derive(Debug)]
struct HeaderMissing(HeaderName);

impl Match for HeaderMissing {
    fn matches(&self, request: &Request) -> bool {
        !request.headers.contains_key(&self.0)
    }
}

/// Matches requests that omit a header, complementing Wiremock's `header_exists` matcher.
fn header_missing(header: HeaderName) -> HeaderMissing {
    HeaderMissing(header)
}

/// Loads the wheel fixture served by each redirect target.
pub(super) fn wheel() -> Result<Vec<u8>> {
    Ok(fs_err::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/links/ok-1.0.0-py3-none-any.whl"),
    )?)
}

/// Reads wheel metadata through the authenticated source URL shared by each redirect scenario.
async fn assert_wheel_metadata_readable(
    source_server: &MockServer,
    range_request: MetadataRangeRequest,
) -> Result<()> {
    let cache = Cache::temp()?.init().await?;
    let client = RegistryClientBuilder::new(
        BaseClientBuilder::default()
            .retries(0)
            .metadata_range_request(range_request),
        cache,
    )
    .build()?;
    let url = authenticated_url(
        &source_server.uri(),
        "/artifact",
        "source-user",
        "source-password",
    )?;
    let dist = BuiltDist::DirectUrl(DirectUrlBuiltDist {
        filename: WheelFilename::from_str("ok-1.0.0-py3-none-any.whl")?,
        location: Box::new(SafeUrl::parse(&url)?),
        url: VerbatimUrl::from_str(&url)?,
        size: None,
    });
    let metadata = client
        .wheel_metadata(
            &dist,
            &GitResolver::default(),
            &IndexCapabilities::default(),
            None,
        )
        .await?;
    assert_eq!(metadata.version.to_string(), "1.0.0");
    Ok(())
}

/// Adds Basic authentication credentials to a Wiremock server URL.
fn authenticated_url(base: &str, path: &str, username: &str, password: &str) -> Result<String> {
    Ok(format!(
        "http://{username}:{password}@{}{path}",
        base.strip_prefix("http://")
            .context("mock server URL should use HTTP")?
    ))
}

/// Serves a byte range from the wheel fixture, as an artifact host would.
pub(super) fn wheel_range_response(request: &Request, wheel: &[u8]) -> ResponseTemplate {
    let Some((start, end)) = request
        .headers
        .get(RANGE)
        .and_then(|range| range.to_str().ok())
        .and_then(|range| parse_byte_range(range, wheel.len()))
    else {
        return ResponseTemplate::new(416)
            .insert_header(ACCEPT_RANGES, "bytes")
            .insert_header(CONTENT_RANGE, format!("bytes */{}", wheel.len()));
    };
    ResponseTemplate::new(206)
        .insert_header(ACCEPT_RANGES, "bytes")
        .insert_header(
            CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", wheel.len()),
        )
        .set_body_raw(wheel[start..=end].to_vec(), "application/octet-stream")
}

/// Parses the single byte-range forms emitted by the range reader.
fn parse_byte_range(range: &str, length: usize) -> Option<(usize, usize)> {
    let range = range.strip_prefix("bytes=")?;
    let (start, end) = range.split_once('-')?;

    if start.is_empty() {
        let suffix = end.parse::<usize>().ok()?;
        return (suffix > 0 && length > 0).then(|| (length.saturating_sub(suffix), length - 1));
    }

    let start = start.parse::<usize>().ok()?;
    if start >= length {
        return None;
    }
    let end = if end.is_empty() {
        length - 1
    } else {
        end.parse::<usize>().ok()?.min(length - 1)
    };
    (start <= end).then_some((start, end))
}
