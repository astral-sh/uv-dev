//! [`AsyncHttpRangeReader`] implements [`AsyncRead`] and [`AsyncSeek`] for remote files using HTTP
//! range requests. This lets callers read selected entries from a ZIP archive without downloading
//! the entire file.
//!
//! Many small reads can require many HTTP requests. Use [`AsyncHttpRangeReader::prefetch`] to
//! download a range in the background. Subsequent reads from that range use the cached bytes.

#![expect(
    clippy::disallowed_types,
    reason = "The range reader takes `uv_reqwest::Url` directly for HTTP requests"
)]

mod error;
mod sparse_range;

use futures::{FutureExt, Stream, StreamExt};
use http_content_range::{ContentRange, ContentRangeBytes};
use sparse_range::SparseRange;
use std::fmt::Debug;
use std::ops::{Deref, DerefMut};
use std::{
    collections::BTreeMap,
    fmt,
    io::{self, SeekFrom},
    ops::Range,
    pin::Pin,
    sync::{self, Arc},
    task::{Context, Poll, ready},
};
use tokio::{
    io::{AsyncRead, AsyncSeek, ReadBuf},
    sync::watch::Sender,
    sync::{Mutex, watch},
};
use tokio_stream::wrappers::WatchStream;
use tokio_util::sync::PollSender;
use tracing::{Instrument, info_span};
use uv_reqwest::header::HeaderMap;
use uv_reqwest::{Response, Url};

pub use error::AsyncHttpRangeReaderError;

/// Read and seek through a remote file using HTTP range requests.
///
/// See the [`crate`] level documentation for more information.
///
/// The general entrypoint is [`AsyncHttpRangeReader::new`]. Depending on the
/// [`CheckSupportMethod`], this will either call [`AsyncHttpRangeReader::initial_tail_request`] or
/// [`AsyncHttpRangeReader::initial_head_request`] to send the initial request and then
/// [`AsyncHttpRangeReader::from_range_response`] or [`AsyncHttpRangeReader::from_head_response`] to
/// initialize the async reader. If you want to apply a caching layer, you can send the initial head
/// (or tail) request yourself with your cache headers (e.g. through the
/// [http-cache-semantics](https://docs.rs/http-cache-semantics) crate):
///
/// ```rust
/// # use uv_reqwest::Url;
/// # use uv_http_range_reader::{AsyncHttpRangeReader, AsyncHttpRangeReaderError};
/// # use uv_reqwest::header::HeaderMap;
/// async fn get_reader_cached(
///     url: Url,
/// ) -> Result<Option<AsyncHttpRangeReader>, AsyncHttpRangeReaderError> {
///     let etag = "63c550e8-5ae";
///     let client = uv_reqwest::Client::new();
///     let response = client
///         .head(url.clone())
///         .header(uv_reqwest::header::IF_NONE_MATCH, etag)
///         .send()
///         .await?;
///     if response.status() == uv_reqwest::StatusCode::NOT_MODIFIED {
///         Ok(None)
///     } else {
///         let reader = AsyncHttpRangeReader::from_head_response(client, response, url, HeaderMap::default()).await?;
///         Ok(Some(reader))
///     }
/// }
/// ```
#[derive(Debug)]
pub struct AsyncHttpRangeReader {
    inner: Mutex<Inner>,
    len: u64,
}

#[derive(Default, Clone, Debug)]
struct StreamerState {
    resident_range: SparseRange,
    requested_ranges: Vec<Range<u64>>,
    error: Option<AsyncHttpRangeReaderError>,
}

/// Loaded segments of a larger `Vec<u8>` (the remote file), indexed by start position.
#[derive(Default)]
struct Chunks(BTreeMap<usize, Vec<u8>>);

impl fmt::Debug for Chunks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Don't leak the (potentially sensitive) bytes on debug, show only the ranges for
        // debugging.
        let ranges = self
            .0
            .iter()
            .map(|(start, bytes)| *start..*start + bytes.len());
        f.debug_list().entries(ranges).finish()
    }
}

impl Deref for Chunks {
    type Target = BTreeMap<usize, Vec<u8>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Chunks {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Downloaded chunks owned by both the reader and its background download task.
///
/// Each requested range grows one buffer as bytes arrive. This releases the HTTP buffers and keeps
/// fragmented responses compact. Ranges do not overlap. The lock is never held across an await.
#[derive(Debug)]
struct SharedCache {
    chunks: sync::Mutex<Chunks>,
    /// The length of the remote file.
    len: usize,
}

impl SharedCache {
    fn new(len: u64) -> Result<Self, AsyncHttpRangeReaderError> {
        // On 32-bit platforms, we only support files up to 4GB (the max of `Vec<u8>`).
        let len = usize::try_from(len).map_err(|_| AsyncHttpRangeReaderError::FileTooLarge(len))?;
        Ok(Self {
            len,
            chunks: sync::Mutex::new(Chunks::default()),
        })
    }

    /// Create or add to a chunk starting at the given offset.
    fn create_or_extend_chunk(
        &self,
        offset: usize,
        bytes: &[u8],
    ) -> Result<(), AsyncHttpRangeReaderError> {
        let Ok(mut chunks) = self.chunks.lock() else {
            return Err(AsyncHttpRangeReaderError::LockPoisoned);
        };
        let _new_len = {
            let entry = chunks.entry(offset).or_default();
            entry.extend_from_slice(bytes);
            entry.len()
        };
        // Check that the chunks are non-overlapping.
        #[cfg(debug_assertions)]
        {
            if let Some((next_start, _)) = chunks
                .range((
                    std::ops::Bound::Excluded(offset),
                    std::ops::Bound::Unbounded,
                ))
                .next()
            {
                assert!(offset + _new_len <= *next_start);
            }
        }
        Ok(())
    }

    /// Read a range of bytes known to be part of the storage.
    ///
    /// This includes reads across chunk boundaries.
    fn read(&self, range: Range<usize>, buf: &mut ReadBuf<'_>) -> io::Result<()> {
        let chunks = self
            .chunks
            .lock()
            .map_err(|_| io::Error::other(AsyncHttpRangeReaderError::LockPoisoned))?;
        let (&first_stored_start, _) = chunks
            .range(..=range.start)
            .next_back()
            .expect("resident range must have a cached chunk");
        let mut offset = range.start;
        // Iterate over all chunks in the request range.
        for (&start, bytes) in chunks.range(first_stored_start..range.end) {
            let end = range.end.min(start + bytes.len());
            buf.put_slice(&bytes[offset - start..end - start]);
            offset = end;
        }
        assert_eq!(offset, range.end, "resident range must be fully cached");
        Ok(())
    }
}

#[derive(Debug)]
struct Inner {
    /// Downloaded chunks shared with the background task. `resident_range` tracks their coverage.
    data: Arc<SharedCache>,

    /// The current read position in the stream
    pos: u64,

    /// The range of bytes that have been requested for download
    requested_range: SparseRange,

    /// The range of bytes that have actually been downloaded to `data`.
    streamer_state: StreamerState,

    /// A channel receiver that holds the last downloaded range (or an error) from the background
    /// task.
    streamer_state_rx: WatchStream<StreamerState>,

    /// A channel sender to send range requests to the background task
    ///
    /// Contract: All ranges sent must be inside the file.
    request_tx: tokio::sync::mpsc::Sender<Range<u64>>,

    /// An optional object to reserve a slot in the `request_tx` sender. When in the process of
    /// sending a requests this contains an actual value.
    poll_request_tx: Option<PollSender<Range<u64>>>,
}

/// For the initial request, we support either directly requesting N bytes from the end for file
/// or, if you the server doesn't support negative byte offsets, starting with a HEAD request
/// instead
pub enum CheckSupportMethod {
    /// Perform a range request with a negative byte range. This will return the N bytes from the
    /// *end* of the file as well as the file-size. This is especially useful to also immediately
    /// get some bytes from the end of the file.
    NegativeRangeRequest(u64),

    /// Perform a head request to get the length of the file and check if the server supports range
    /// requests.
    Head,
}

fn error_for_status(response: uv_reqwest::Response) -> uv_reqwest_middleware::Result<Response> {
    response
        .error_for_status()
        .map_err(uv_reqwest_middleware::Error::Reqwest)
}

impl AsyncHttpRangeReader {
    /// Construct a new `AsyncHttpRangeReader`.
    pub async fn new(
        client: impl Into<uv_reqwest_middleware::ClientWithMiddleware>,
        url: Url,
        check_method: CheckSupportMethod,
        extra_headers: HeaderMap,
    ) -> Result<(Self, HeaderMap), AsyncHttpRangeReaderError> {
        let client = client.into();
        match check_method {
            CheckSupportMethod::NegativeRangeRequest(initial_chunk_size) => {
                let response = Self::initial_tail_request(
                    client.clone(),
                    url.clone(),
                    initial_chunk_size,
                    HeaderMap::default(),
                )
                .await?;
                let response_headers = response.headers().clone();
                let self_ = Self::from_range_response(client, response, url, extra_headers).await?;
                Ok((self_, response_headers))
            }
            CheckSupportMethod::Head => {
                let response =
                    Self::initial_head_request(client.clone(), url.clone(), HeaderMap::default())
                        .await?;
                let response_headers = response.headers().clone();
                let self_ = Self::from_head_response(client, response, url, extra_headers).await?;
                Ok((self_, response_headers))
            }
        }
    }

    /// Send an initial range request to determine if the remote accepts range
    /// requests. This will return a number of bytes from the end of the stream. Use the
    /// `initial_chunk_size` parameter to define how many bytes should be requested from the end.
    pub async fn initial_tail_request(
        client: impl Into<uv_reqwest_middleware::ClientWithMiddleware>,
        url: uv_reqwest::Url,
        initial_chunk_size: u64,
        extra_headers: HeaderMap,
    ) -> Result<Response, AsyncHttpRangeReaderError> {
        let client = client.into();
        let tail_response = client
            .get(url)
            .header(
                uv_reqwest::header::RANGE,
                format!("bytes=-{initial_chunk_size}"),
            )
            .headers(extra_headers)
            .send()
            .await
            .and_then(error_for_status)
            .map_err(Arc::new)
            .map_err(AsyncHttpRangeReaderError::HttpError)?;
        Ok(tail_response)
    }

    #[deprecated(note = "use `from_range_response` instead")]
    pub async fn from_tail_response(
        client: impl Into<uv_reqwest_middleware::ClientWithMiddleware>,
        tail_request_response: Response,
        url: Url,
        extra_headers: HeaderMap,
    ) -> Result<Self, AsyncHttpRangeReaderError> {
        Self::from_range_response(client, tail_request_response, url, extra_headers).await
    }

    /// Initialize the reader from [`AsyncHttpRangeReader::initial_tail_request`] (or a user
    /// provided range response)
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "The download task must start when the caller polls the future."
    )]
    pub async fn from_range_response(
        client: impl Into<uv_reqwest_middleware::ClientWithMiddleware>,
        response: Response,
        url: Url,
        extra_headers: HeaderMap,
    ) -> Result<Self, AsyncHttpRangeReaderError> {
        let client = client.into();

        // Get the size of the file from this initial request
        let content_range_header = response
            .headers()
            .get(uv_reqwest::header::CONTENT_RANGE)
            .ok_or(AsyncHttpRangeReaderError::ContentRangeMissing)?
            .to_str()
            .map_err(|_err| AsyncHttpRangeReaderError::ContentRangeMissing)?;
        // The parser ensures finish < complete_length
        let content_range = ContentRange::parse(content_range_header).ok_or_else(|| {
            AsyncHttpRangeReaderError::ContentRangeParser(content_range_header.to_string())
        })?;
        let ContentRange::Bytes(ContentRangeBytes {
            first_byte: start,
            last_byte: end_inclusive,
            complete_length,
        }) = content_range
        else {
            return Err(AsyncHttpRangeReaderError::HttpRangeRequestUnsupported);
        };

        let data = Arc::new(SharedCache::new(complete_length)?);

        let requested_range = SparseRange::from_range(start..end_inclusive + 1);

        // adding more than 2 entries to the channel would block the sender. I assumed two would
        // suffice because I would want to 1) prefetch a certain range and 2) read stuff via the
        // AsyncRead implementation. Any extra would simply have to wait for one of these to
        // succeed. I eventually used 10 because who cares.
        let (request_tx, request_rx) = tokio::sync::mpsc::channel(10);
        let (state_tx, state_rx) = watch::channel(StreamerState::default());
        tokio::spawn(run_streamer(
            client,
            url,
            extra_headers,
            Some((response, start, end_inclusive + 1)),
            Arc::clone(&data),
            state_tx,
            request_rx,
        ));

        // Configure the initial state of the streamer.
        let mut streamer_state = StreamerState::default();
        streamer_state
            .requested_ranges
            .push(start..end_inclusive + 1);

        let reader = Self {
            len: data.len as u64,
            inner: Mutex::new(Inner {
                data,
                pos: 0,
                requested_range,
                streamer_state,
                streamer_state_rx: WatchStream::new(state_rx),
                request_tx,
                poll_request_tx: None,
            }),
        };
        Ok(reader)
    }

    /// Send an initial range request to determine if the remote accepts range
    /// requests and get the content length
    pub async fn initial_head_request(
        client: impl Into<uv_reqwest_middleware::ClientWithMiddleware>,
        url: uv_reqwest::Url,
        extra_headers: HeaderMap,
    ) -> Result<Response, AsyncHttpRangeReaderError> {
        let client = client.into();

        // Perform a HEAD request to get the content-length.
        let head_response = client
            .head(url.clone())
            .headers(extra_headers)
            .send()
            .await
            .and_then(error_for_status)
            .map_err(Arc::new)
            .map_err(AsyncHttpRangeReaderError::HttpError)?;
        Ok(head_response)
    }

    /// Initialize the reader from [`AsyncHttpRangeReader::initial_head_request`] (or a user
    /// provided response)
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "The download task must start when the caller polls the future."
    )]
    pub async fn from_head_response(
        client: impl Into<uv_reqwest_middleware::ClientWithMiddleware>,
        head_response: Response,
        url: Url,
        extra_headers: HeaderMap,
    ) -> Result<Self, AsyncHttpRangeReaderError> {
        let client = client.into();

        // Are range requests supported?
        if head_response
            .headers()
            .get(uv_reqwest::header::ACCEPT_RANGES)
            .and_then(|h| h.to_str().ok())
            != Some("bytes")
        {
            return Err(AsyncHttpRangeReaderError::HttpRangeRequestUnsupported);
        }

        let content_length: u64 = head_response
            .headers()
            .get(uv_reqwest::header::CONTENT_LENGTH)
            .ok_or(AsyncHttpRangeReaderError::ContentLengthMissing)?
            .to_str()
            .map_err(|_err| AsyncHttpRangeReaderError::ContentLengthMissing)?
            .parse()
            .map_err(|_err| AsyncHttpRangeReaderError::ContentLengthMissing)?;

        let data = Arc::new(SharedCache::new(content_length)?);

        let requested_range = SparseRange::default();

        // adding more than 2 entries to the channel would block the sender. I assumed two would
        // suffice because I would want to 1) prefetch a certain range and 2) read stuff via the
        // AsyncRead implementation. Any extra would simply have to wait for one of these to
        // succeed. I eventually used 10 because who cares.
        let (request_tx, request_rx) = tokio::sync::mpsc::channel(10);
        let (state_tx, state_rx) = watch::channel(StreamerState::default());
        tokio::spawn(run_streamer(
            client,
            url,
            extra_headers,
            None,
            Arc::clone(&data),
            state_tx,
            request_rx,
        ));

        // Configure the initial state of the streamer.
        let streamer_state = StreamerState::default();

        let reader = Self {
            len: data.len as u64,
            inner: Mutex::new(Inner {
                data,
                pos: 0,
                requested_range,
                streamer_state,
                streamer_state_rx: WatchStream::new(state_rx),
                request_tx,
                poll_request_tx: None,
            }),
        };
        Ok(reader)
    }

    /// Returns the ranges that this instance actually performed HTTP requests for.
    pub async fn requested_ranges(&self) -> Vec<Range<u64>> {
        let mut inner = self.inner.lock().await;
        if let Some(Some(new_state)) = inner.streamer_state_rx.next().now_or_never() {
            inner.streamer_state = new_state;
        }
        inner.streamer_state.requested_ranges.clone()
    }

    /// Prefetches a range of bytes from the remote. When specifying a large range this can
    /// drastically reduce the number of requests required to the server.
    pub async fn prefetch(&mut self, bytes: Range<u64>) {
        let inner = self.inner.get_mut();

        // Clamp the range to the file size and skip empty requests.
        let range = bytes.start..(bytes.end.min(inner.data.len as u64));
        if range.start >= range.end {
            return;
        }

        // Check if the range has been requested or not.
        let inner = self.inner.get_mut();
        if let Some((new_range, _)) = inner.requested_range.cover(range.clone()) {
            let _ = inner.request_tx.send(range).await;
            inner.requested_range = new_range;
        }
    }

    /// Returns the length of the stream in bytes
    #[expect(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.len
    }
}

/// A task that will download parts from the remote archive and "send" them to the frontend as they
/// become available.
#[tracing::instrument(
    target = "async_http_range_reader",
    name = "fetch_ranges",
    skip_all,
    fields(url)
)]
async fn run_streamer(
    client: uv_reqwest_middleware::ClientWithMiddleware,
    url: Url,
    extra_headers: HeaderMap,
    response: Option<(Response, u64, u64)>,
    data: Arc<SharedCache>,
    mut state_tx: Sender<StreamerState>,
    mut request_rx: tokio::sync::mpsc::Receiver<Range<u64>>,
) {
    let mut state = StreamerState::default();

    if let Some((response, start, end_exclusive)) = response {
        // Add the initial range to the state
        state.requested_ranges.push(start..end_exclusive);

        // Stream the initial data in memory
        if !stream_response(
            response,
            start,
            end_exclusive,
            &data,
            &mut state_tx,
            &mut state,
        )
        .await
        {
            return;
        }
    }

    // Listen for any new incoming requests
    'outer: while let Some(range) = request_rx.recv().await {
        // Determine the range that we need to cover
        let uncovered_ranges = match state.resident_range.cover(range) {
            None => continue,
            Some((_, uncovered_ranges)) => uncovered_ranges,
        };

        // Download and stream each range.
        for range in uncovered_ranges {
            // Update the requested ranges
            state
                .requested_ranges
                .push(*range.start()..*range.end() + 1);

            // Execute the request
            let range_string = format!("bytes={}-{}", range.start(), range.end());
            let span = info_span!(target: "async_http_range_reader", "fetch_range", range = range_string.as_str());
            let response = match client
                .get(url.clone())
                .header(uv_reqwest::header::RANGE, range_string)
                .headers(extra_headers.clone())
                .send()
                .instrument(span)
                .await
                .and_then(error_for_status)
                .map_err(std::io::Error::other)
            {
                Err(e) => {
                    state.error = Some(e.into());
                    let _ = state_tx.send(state);
                    break 'outer;
                }
                Ok(response) => response,
            };

            if let Err(err) =
                validate_content_range(&response, *range.start(), *range.end(), data.len)
            {
                state.error = Some(err);
                let _ = state_tx.send(state);
                break 'outer;
            }

            // If the server returns a successful, but non-206 response (e.g., 200), then it
            // doesn't support range requests (even if the `Accept-Ranges` header is set).
            if response.status() != uv_reqwest::StatusCode::PARTIAL_CONTENT {
                state.error = Some(AsyncHttpRangeReaderError::HttpRangeRequestUnsupported);
                let _ = state_tx.send(state);
                break 'outer;
            }

            if !stream_response(
                response,
                *range.start(),
                *range.end() + 1,
                &data,
                &mut state_tx,
                &mut state,
            )
            .await
            {
                break 'outer;
            }
        }
    }
}

/// Ensure that the response range headers match the request range headers
fn validate_content_range(
    response: &Response,
    expected_start: u64,
    expected_end_inclusive: u64,
    expected_complete_length: usize,
) -> Result<(), AsyncHttpRangeReaderError> {
    let content_range_header = response
        .headers()
        .get(uv_reqwest::header::CONTENT_RANGE)
        .ok_or(AsyncHttpRangeReaderError::ContentRangeMissing)?
        .to_str()
        .map_err(|_err| AsyncHttpRangeReaderError::ContentRangeMissing)?;
    let content_range = ContentRange::parse(content_range_header).ok_or_else(|| {
        AsyncHttpRangeReaderError::ContentRangeParser(content_range_header.to_string())
    })?;
    let ContentRange::Bytes(ContentRangeBytes {
        first_byte: actual_start,
        last_byte: actual_end_inclusive,
        complete_length: actual_complete_length,
    }) = content_range
    else {
        return Err(AsyncHttpRangeReaderError::HttpRangeRequestUnsupported);
    };
    if expected_start != actual_start
        || expected_end_inclusive != actual_end_inclusive
        || expected_complete_length as u64 != actual_complete_length
    {
        return Err(AsyncHttpRangeReaderError::RangeMismatch {
            expected_start,
            expected_end_inclusive,
            expected_complete_length,
            actual_start,
            actual_end_inclusive,
            actual_complete_length,
        });
    }

    Ok(())
}

/// Appends response chunks to the range's buffer, updating progress in between.
/// Returns `true` if everything went fine, `false` if anything went wrong. The error state, if any,
/// is stored in `state_tx` so the "frontend" will consume it.
///
/// The response must return bytes for the range of precisely `start..end_exclusive`.
async fn stream_response(
    tail_request_response: Response,
    start: u64,
    end_exclusive: u64,
    data: &SharedCache,
    state_tx: &mut Sender<StreamerState>,
    state: &mut StreamerState,
) -> bool {
    // Enforce request channel contract
    assert!(
        end_exclusive <= data.len as u64,
        "end is outside of file {} > {}",
        end_exclusive,
        data.len
    );

    let mut offset = start;
    let mut byte_stream = tail_request_response.bytes_stream();
    while let Some(bytes) = byte_stream.next().await {
        let bytes = match bytes {
            Err(e) => {
                state.error = Some(e.into());
                let _ = state_tx.send(state.clone());
                return false;
            }
            Ok(bytes) => bytes,
        };

        if bytes.is_empty() {
            continue;
        }

        // Prevent the server from sending more bytes than advertised in a response
        if bytes.len() as u64 > end_exclusive - offset {
            state.error = Some(AsyncHttpRangeReaderError::ResponseTooLong {
                expected: end_exclusive - start,
            });
            let _ = state_tx.send(state.clone());
            return false;
        }

        offset += bytes.len() as u64;

        // Copy into one growing buffer as we go, reusing the same buffer through identical `start`.
        let chunk_start = usize::try_from(start).expect("chunk start fits within the cache length");
        match data.create_or_extend_chunk(chunk_start, &bytes) {
            Ok(()) => {}
            Err(err) => {
                state.error = Some(err);
                let _ = state_tx.send(state.clone());
                return false;
            }
        }

        // Update the range of bytes that have been downloaded
        state.resident_range.update(start..offset);

        // Notify anyone that's listening that we have downloaded some extra data
        if state_tx.send(state.clone()).is_err() {
            // If we failed to set the state it means there is no receiver. In that case we should
            // just exit.
            return false;
        }
    }

    // Prevent the server from sending less bytes than advertised in a response
    if offset != end_exclusive {
        state.error = Some(AsyncHttpRangeReaderError::ResponseTooShort {
            expected: end_exclusive - start,
            actual: offset - start,
        });
        let _ = state_tx.send(state.clone());
        return false;
    }

    true
}

impl AsyncSeek for AsyncHttpRangeReader {
    fn start_seek(self: Pin<&mut Self>, position: SeekFrom) -> io::Result<()> {
        let me = self.get_mut();
        let inner = me.inner.get_mut();

        inner.pos = match position {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::End(relative) => (inner.data.len as u64).checked_add_signed(relative),
            SeekFrom::Current(relative) => inner.pos.checked_add_signed(relative),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid seek position"))?;

        Ok(())
    }

    fn poll_complete(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
        let inner = self.inner.get_mut();
        Poll::Ready(Ok(inner.pos))
    }
}

impl AsyncRead for AsyncHttpRangeReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let inner = me.inner.get_mut();

        // If a previous error occurred we return that.
        if let Some(e) = inner.streamer_state.error.as_ref() {
            return Poll::Ready(Err(io::Error::other(e.clone())));
        }

        // Determine the range to be fetched
        let range = inner.pos
            ..inner
                .pos
                .saturating_add(buf.remaining() as u64)
                .min(inner.data.len as u64);
        if range.start >= range.end {
            return Poll::Ready(Ok(()));
        }

        // Ensure we requested the required bytes
        while !inner.requested_range.is_covered(range.clone()) {
            // If there is an active range request wait for it to complete
            if let Some(mut poll) = inner.poll_request_tx.take() {
                match poll.poll_reserve(cx) {
                    Poll::Ready(_) => {
                        let _ = poll.send_item(range.clone());
                        inner.requested_range.update(range.clone());
                        break;
                    }
                    Poll::Pending => {
                        inner.poll_request_tx = Some(poll);
                        return Poll::Pending;
                    }
                }
            }

            // Request the range
            inner.poll_request_tx = Some(PollSender::new(inner.request_tx.clone()));
        }

        // If there is still a request poll open but there is no need for a request, abort it.
        if let Some(mut poll) = inner.poll_request_tx.take() {
            poll.abort_send();
        }

        loop {
            // Is the range already available?
            if inner
                .streamer_state
                .resident_range
                .is_covered(range.clone())
            {
                let start =
                    usize::try_from(range.start).expect("range start fits within the cache length");
                let end =
                    usize::try_from(range.end).expect("range end fits within the cache length");
                inner.data.read(start..end, buf)?;
                inner.pos = range.end;
                return Poll::Ready(Ok(()));
            }

            // Otherwise wait for new data to come in
            match ready!(Pin::new(&mut inner.streamer_state_rx).poll_next(cx)) {
                None => {
                    let error = AsyncHttpRangeReaderError::DownloadTaskStopped;
                    inner.streamer_state.error = Some(error.clone());
                    return Poll::Ready(Err(io::Error::other(error)));
                }
                Some(state) => {
                    inner.streamer_state = state;
                    if let Some(e) = inner.streamer_state.error.as_ref() {
                        return Poll::Ready(Err(io::Error::other(e.clone())));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod lifetime_tests;

#[cfg(test)]
mod test {
    use super::*;
    use async_zip::base::write::ZipFileWriter;
    use async_zip::tokio::read::seek::ZipFileReader;
    use async_zip::{Compression, ZipEntryBuilder};
    use futures::AsyncReadExt;
    use std::assert_matches;
    use std::time::Duration;
    use test_case::test_case;
    use tokio::io::AsyncReadExt as _;
    use uv_reqwest::header;
    use uv_reqwest::{Client, StatusCode};
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    #[test]
    fn sparse_cache_reads_across_chunks() {
        // A few bytes at the end of a huge file must not allocate storage for the holes.
        let cache = SharedCache::new(isize::MAX as u64).unwrap();
        let start = cache.len - 16;
        cache.create_or_extend_chunk(start + 8, b"89ab").unwrap();
        cache.create_or_extend_chunk(0, b"other range").unwrap();
        cache.create_or_extend_chunk(start, b"0123").unwrap();
        cache.create_or_extend_chunk(start + 4, b"4567").unwrap();

        let mut output = [b'?'; 10];
        let mut buf = ReadBuf::new(&mut output);
        buf.put_slice(b">");
        cache.read(start + 2..start + 10, &mut buf).unwrap();
        assert_eq!(buf.filled(), b">23456789");
        assert_eq!(&output, b">23456789?");
    }

    #[tokio::test]
    async fn closed_download_stream_returns_terminal_error() {
        let response = http::Response::builder()
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, "4")
            .body("")
            .unwrap();
        let mut reader = AsyncHttpRangeReader::from_head_response(
            Client::builder().no_proxy().build().unwrap(),
            response.into(),
            Url::parse("http://localhost/file").unwrap(),
            HeaderMap::new(),
        )
        .await
        .unwrap();

        let (state_tx, state_rx) = watch::channel(StreamerState::default());
        drop(state_tx);
        let inner = reader.inner.get_mut();
        inner.streamer_state_rx = WatchStream::new(state_rx);
        // Treat the range as requested so the read does not issue an HTTP request.
        inner.requested_range = SparseRange::from_range(0..4);

        let mut contents = [0; 4];
        let error = tokio::time::timeout(Duration::from_secs(5), reader.read_exact(&mut contents))
            .await
            .unwrap()
            .expect_err("a closed download stream must not leave a read pending");
        assert_matches!(
            error
                .get_ref()
                .and_then(|error| error.downcast_ref::<AsyncHttpRangeReaderError>()),
            Some(AsyncHttpRangeReaderError::DownloadTaskStopped)
        );

        // A cached read must still return the recorded error.
        reader
            .inner
            .get_mut()
            .streamer_state
            .resident_range
            .update(0..4);
        let repeated_error = reader
            .read_exact(&mut contents)
            .await
            .expect_err("the terminal error must be retained");
        assert_eq!(repeated_error.to_string(), error.to_string());
    }

    async fn range_server(bytes: Vec<u8>) -> MockServer {
        let server = MockServer::start().await;
        let len = bytes.len();
        Mock::given(method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(header::CONTENT_LENGTH, len.to_string())
                    .insert_header(header::ACCEPT_RANGES, "bytes"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let range = request.headers[header::RANGE]
                    .to_str()
                    .unwrap()
                    .strip_prefix("bytes=")
                    .unwrap();
                let (start, end) = range.split_once('-').unwrap();
                let end = end.parse::<usize>().unwrap();
                let (start, end) = if start.is_empty() {
                    (len - end, len - 1)
                } else {
                    (start.parse::<usize>().unwrap(), end)
                };
                ResponseTemplate::new(206)
                    .insert_header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
                    .set_body_bytes(&bytes[start..=end])
            })
            .mount(&server)
            .await;
        server
    }

    #[test_case(CheckSupportMethod::Head)]
    #[test_case(CheckSupportMethod::NegativeRangeRequest(8192))]
    #[tokio::test]
    async fn async_range_reader_zip(check_method: CheckSupportMethod) {
        let mut archive = ZipFileWriter::new(Vec::new());
        let metadata = ZipEntryBuilder::new("metadata.json".into(), Compression::Stored);
        archive
            .write_entry_whole(metadata, br#"{"version": 2}"#)
            .await
            .unwrap();
        // Keep the metadata outside the suffix containing the central directory.
        let payload = ZipEntryBuilder::new("payload".into(), Compression::Stored);
        archive
            .write_entry_whole(payload, &vec![0; 64 * 1024])
            .await
            .unwrap();
        let bytes = archive.close().await.unwrap();
        let file_size = bytes.len() as u64;
        let server = range_server(bytes).await;

        let (mut range, _) = AsyncHttpRangeReader::new(
            Client::builder().no_proxy().build().unwrap(),
            Url::parse(&server.uri()).unwrap(),
            check_method,
            HeaderMap::default(),
        )
        .await
        .expect("could not download range");

        // Make sure we have read the last couple of bytes
        range.prefetch(range.len() - 8192..range.len()).await;

        assert_eq!(range.len(), file_size);

        let mut reader = ZipFileReader::with_tokio(tokio::io::BufReader::with_capacity(1, range))
            .await
            .unwrap();

        assert_eq!(
            reader
                .file()
                .entries()
                .iter()
                .map(|e| e.filename().as_str().unwrap_or(""))
                .collect::<Vec<_>>(),
            ["metadata.json", "payload"]
        );

        // Get the number of performed requests so far
        let request_ranges = reader
            .inner_mut()
            .get_mut()
            .get_mut()
            .requested_ranges()
            .await;
        assert_eq!(request_ranges.len(), 1);
        assert_eq!(
            request_ranges[0].end - request_ranges[0].start,
            8192,
            "first request should be the size of the initial chunk size"
        );
        assert_eq!(
            request_ranges[0].end, file_size,
            "first request should be at the end"
        );

        // Prefetch the data for the metadata.json file
        let entry = reader.file().entries().first().unwrap();
        let offset = entry.header_offset();
        // Get the size of the entry plus the header + size of the filename. We should also actually
        // include bytes for the extra fields but we don't have that information.
        let size = entry.compressed_size() + 30 + entry.filename().as_bytes().len() as u64;

        // Round up to cover the ZIP reader's buffered reads.
        let buffer_size = 8192;
        let size = size.div_ceil(buffer_size) * buffer_size;

        // Fetch the bytes from the zip archive that contain the requested file.
        reader
            .inner_mut()
            .get_mut()
            .get_mut()
            .prefetch(offset..offset + size)
            .await;

        // Read the contents of the metadata.json file
        let mut contents = String::new();
        reader
            .reader_with_entry(0)
            .await
            .unwrap()
            .read_to_string(&mut contents)
            .await
            .unwrap();

        // Get the number of performed requests
        let request_ranges = reader
            .inner_mut()
            .get_mut()
            .get_mut()
            .requested_ranges()
            .await;

        assert_eq!(contents, r#"{"version": 2}"#);
        assert_eq!(request_ranges.len(), 2);
        assert_eq!(
            request_ranges[1],
            0..size,
            "expected only two range requests"
        );
    }

    #[test_case(CheckSupportMethod::Head)]
    #[test_case(CheckSupportMethod::NegativeRangeRequest(8192))]
    #[tokio::test]
    async fn async_range_reader(check_method: CheckSupportMethod) {
        // Exercise multiple full reads and a short final read.
        let bytes = (0..=250u8)
            .cycle()
            .take(2 * 1024 * 1024 + 123)
            .collect::<Vec<_>>();
        let server = range_server(bytes.clone()).await;

        let (mut range, _) = AsyncHttpRangeReader::new(
            Client::builder().no_proxy().build().unwrap(),
            Url::parse(&server.uri()).unwrap(),
            check_method,
            HeaderMap::default(),
        )
        .await
        .expect("could not download range");

        let mut buffer = vec![0; 64 * 1024];
        let mut offset = 0;
        loop {
            let count = range.read(&mut buffer).await.unwrap();
            if count == 0 {
                break;
            }
            assert_eq!(buffer[..count], bytes[offset..offset + count]);
            offset += count;
        }
        assert_eq!(offset, bytes.len());
    }

    #[tokio::test]
    async fn test_not_found() {
        let server = MockServer::start().await;
        let err = AsyncHttpRangeReader::new(
            Client::builder().no_proxy().build().unwrap(),
            Url::parse(&server.uri()).unwrap(),
            CheckSupportMethod::Head,
            HeaderMap::default(),
        )
        .await
        .expect_err("expected an error");

        assert_matches!(
            err, AsyncHttpRangeReaderError::HttpError(err) if err.status() == Some(StatusCode::NOT_FOUND)
        );
    }

    /// Spawn a server where HEAD reports `head_content_length` bytes and range requests always
    /// claim to be `pretend_size` bytes, while actually serving `actual_size`.
    async fn spawn_mismatch_server(
        head_content_length: usize,
        pretend_size: usize,
        actual_size: usize,
    ) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(header::CONTENT_LENGTH, head_content_length.to_string())
                    .insert_header(header::ACCEPT_RANGES, "bytes"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let range = request.headers[header::RANGE]
                    .to_str()
                    .unwrap()
                    .strip_prefix("bytes=")
                    .unwrap();
                let (start, _) = range.split_once('-').unwrap();
                let start = start.parse::<usize>().unwrap();
                let end = start + pretend_size - 1;
                ResponseTemplate::new(206)
                    .insert_header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{end}/{head_content_length}"),
                    )
                    .set_body_bytes(vec![1; actual_size])
            })
            .mount(&server)
            .await;
        server
    }

    /// HEAD says 512 bytes, but range responses return 1024 bytes, beyond the file's end.
    #[tokio::test]
    async fn test_content_length_response_beyond_content_length() {
        /// Extract the [`AsyncHttpRangeReaderError`] from an `io::Error` returned by `read`.
        fn into_range_error(err: std::io::Error) -> AsyncHttpRangeReaderError {
            err.into_inner()
                .unwrap()
                .downcast::<AsyncHttpRangeReaderError>()
                .map(|e| *e)
                .unwrap()
        }

        let cases: Vec<(usize, usize, usize, Option<AsyncHttpRangeReaderError>)> = vec![
            // Baseline
            (512, 512, 512, None),
            // The requested and declared length is 512, while the actual content is 1024
            (
                512,
                512,
                1024,
                Some(AsyncHttpRangeReaderError::ResponseTooLong { expected: 512 }),
            ),
            // The declared total length is 512, but it says and sends a range of 1024
            (
                512,
                1024,
                1024,
                Some(AsyncHttpRangeReaderError::ContentRangeParser(
                    "bytes 0-1023/512".to_string(),
                )),
            ),
            // The declared total length is 512, but it says a range of 1024
            (
                512,
                1024,
                512,
                Some(AsyncHttpRangeReaderError::ContentRangeParser(
                    "bytes 0-1023/512".to_string(),
                )),
            ),
            // Baseline
            (1024, 512, 512, None),
            // We requested 512, but we're getting 1024
            (
                1024,
                512,
                1024,
                Some(AsyncHttpRangeReaderError::ResponseTooLong { expected: 512 }),
            ),
            // We requested 512, but we're getting 1024
            (
                1024,
                1024,
                1024,
                Some(AsyncHttpRangeReaderError::RangeMismatch {
                    expected_start: 0,
                    expected_end_inclusive: 511,
                    expected_complete_length: 1024,
                    actual_start: 0,
                    actual_end_inclusive: 1023,
                    actual_complete_length: 1024,
                }),
            ),
            // We requested 512, but the header says 1024
            (
                1024,
                1024,
                512,
                Some(AsyncHttpRangeReaderError::RangeMismatch {
                    expected_start: 0,
                    expected_end_inclusive: 511,
                    expected_complete_length: 1024,
                    actual_start: 0,
                    actual_end_inclusive: 1023,
                    actual_complete_length: 1024,
                }),
            ),
        ];
        for (head_content_length, range_header_length, range_actual_length, expected_error) in cases
        {
            let server = spawn_mismatch_server(
                head_content_length,
                range_header_length,
                range_actual_length,
            )
            .await;

            let (mut reader, _) = AsyncHttpRangeReader::new(
                Client::builder().no_proxy().build().unwrap(),
                Url::parse(&server.uri()).unwrap(),
                CheckSupportMethod::Head,
                HeaderMap::default(),
            )
            .await
            .unwrap();

            assert_eq!(reader.len(), head_content_length as u64);
            reader.prefetch(0..512).await;

            let mut buf = vec![0u8; 512];
            let result = reader.read(&mut buf).await;
            let label =
                format!("{head_content_length} {range_header_length} {range_actual_length}");
            match expected_error {
                None => {
                    assert_matches!(result, Ok(_), "{label}");
                }
                Some(expected) => {
                    // The nested error don't support `PartialEq`
                    assert_eq!(
                        into_range_error(result.unwrap_err()).to_string(),
                        expected.to_string(),
                        "{label}"
                    );
                }
            }
        }
    }
}
