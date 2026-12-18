use std::assert_matches;
use std::error::Error;
use std::io::SeekFrom;
use std::sync::Arc;
use std::time::Duration;

use test_case::test_case;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::time::timeout;
use tokio_stream::wrappers::WatchStream;
use uv_reqwest::header::HeaderMap;
use uv_reqwest::{Client, StatusCode, Url, header};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::sparse_range::SparseRange;
use crate::{
    AsyncHttpRangeReader, AsyncHttpRangeReaderError, CheckSupportMethod, Inner, SharedCache,
    StreamerState, run_streamer,
};

/// Serve `bytes=0-3` and `bytes=-4`, returning HTTP 500 for other ranges.
async fn spawn_failing_range_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("HEAD"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(header::CONTENT_LENGTH, "16")
                .insert_header(header::ACCEPT_RANGES, "bytes"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(|request: &Request| {
            match request
                .headers
                .get(header::RANGE)
                .and_then(|value| value.to_str().ok())
            {
                Some("bytes=0-3") => ResponseTemplate::new(206)
                    .insert_header(header::CONTENT_RANGE, "bytes 0-3/16")
                    .set_body_string("safe"),
                Some("bytes=-4") => ResponseTemplate::new(206)
                    .insert_header(header::CONTENT_RANGE, "bytes 12-15/16")
                    .set_body_string("89ab"),
                _ => ResponseTemplate::new(500),
            }
        })
        .mount(&server)
        .await;
    server
}

#[test_case(CheckSupportMethod::Head)]
#[test_case(CheckSupportMethod::NegativeRangeRequest(4))]
#[tokio::test]
async fn cached_range_survives_failed_prefetch(
    check_method: CheckSupportMethod,
) -> Result<(), Box<dyn Error>> {
    let server = spawn_failing_range_server().await;
    let url = Url::parse(&server.uri())?;
    let (mut reader, _) = AsyncHttpRangeReader::new(
        Client::builder().no_proxy().build()?,
        url,
        check_method,
        HeaderMap::new(),
    )
    .await?;

    let mut initial = [0; 4];
    reader.read_exact(&mut initial).await?;
    assert_eq!(&initial, b"safe");

    // Wait for the failing download task to terminate without consuming its watch update.
    let request_tx = reader.inner.get_mut().request_tx.clone();
    reader.prefetch(8..12).await;
    timeout(Duration::from_secs(5), request_tx.closed()).await?;

    reader.seek(SeekFrom::Start(0)).await?;
    let mut repeated = [0; 4];
    reader.read_exact(&mut repeated).await?;
    assert_eq!(&repeated, b"safe");

    // A missing range still reports the original HTTP failure.
    reader.seek(SeekFrom::Start(8)).await?;
    let error = reader
        .read_exact(&mut repeated)
        .await
        .expect_err("the failed range must not become readable");
    assert_matches!(
        error.get_ref().and_then(|error| error.downcast_ref::<AsyncHttpRangeReaderError>()),
        Some(AsyncHttpRangeReaderError::IoError(source))
            if source
                .get_ref()
                .and_then(|error| error.downcast_ref::<uv_reqwest_middleware::Error>())
                .and_then(uv_reqwest_middleware::Error::status)
                == Some(StatusCode::INTERNAL_SERVER_ERROR)
    );
    Ok(())
}

#[tokio::test]
async fn cached_range_survives_streamer_cancellation() -> Result<(), Box<dyn Error>> {
    let server = spawn_failing_range_server().await;
    let url = Url::parse(&server.uri())?;
    let data = Arc::new(SharedCache::new(16)?);
    let weak_data = Arc::downgrade(&data);
    let (request_tx, request_rx) = mpsc::channel(10);
    let (state_tx, state_rx) = watch::channel(StreamerState::default());
    let streamer = tokio::spawn(run_streamer(
        Client::builder().no_proxy().build()?.into(),
        url,
        HeaderMap::new(),
        None,
        Arc::clone(&data),
        state_tx,
        request_rx,
    ));
    let mut reader = AsyncHttpRangeReader {
        len: data.len as u64,
        inner: Mutex::new(Inner {
            data,
            pos: 0,
            requested_range: SparseRange::default(),
            streamer_state: StreamerState::default(),
            streamer_state_rx: WatchStream::new(state_rx),
            request_tx,
            poll_request_tx: None,
        }),
    };

    let mut contents = [0; 4];
    reader.read_exact(&mut contents).await?;
    assert_eq!(&contents, b"safe");

    streamer.abort();
    let cancellation = streamer
        .await
        .expect_err("the download task must have been cancelled");
    assert!(cancellation.is_cancelled());
    assert!(weak_data.upgrade().is_some());

    reader.seek(SeekFrom::Start(0)).await?;
    reader.read_exact(&mut contents).await?;
    assert_eq!(&contents, b"safe");

    drop(reader);
    assert!(weak_data.upgrade().is_none());
    Ok(())
}
