# Controlled replay for real uv lockfiles

Release 2 requires newly captured fixtures. It preserves immutable responses,
including on upgrades that force revalidation of mutable responses.

This benchmark proxy leaves the PyPI hostnames, HTTPS scheme, sources, lock
digest, uv cache keys, and client connection pool intact. Capture sends
anonymous requests to pypi.org and files.pythonhosted.org. Replay serves verified
bytes from disk and has no upstream fallback.

## Quick check

Use Linux, Node.js 22.16.0 and OpenSSL 3. Record the actual versions.
Run from this directory.

```sh
sha256sum -c SHA256SUMS
node test.cjs
timeout -k 5 60 node smoke.cjs
```

The offline smoke test generates its own certificates and 4 MiB object. It
checks both ALPN protocols, CONNECT, conditional HEAD/GET, range contents,
concurrency, pacing deadlines, stream cancellation and rejection of cache misses.
It requires only loopback access. Run this test before relying on timings.

## Capture once for both binaries

Create a fixture on a machine with direct PyPI access. Use throwaway project
copies and a sanitized environment. Do not provide credentials. Use one proxy
per fixture directory. Point both uv binaries at the same proxy in turn, using
the initial lock and an empty uv cache each time. Also capture priming and warm
trials and any different requests from the diagnostic binaries. Record the
project, lock, interpreter, uv build, cutoff, options and exact command.

```sh
sh cert.sh /tmp/replay-tls
node server.cjs capture /tmp/responses 18341 /tmp/replay-tls/cert /tmp/replay-tls/key >capture.jsonl &
pid=$!
# Wait for the ready record. From a disposable project, run for example
env -i PATH=/usr/bin:/bin HOME=/tmp/bench-home LANG=C.UTF-8 TZ=UTC \
  HTTPS_PROXY=http://127.0.0.1:18341 HTTP_PROXY=http://127.0.0.1:18341 \
  SSL_CERT_FILE=/tmp/replay-tls/ca.pem UV_CACHE_DIR=/tmp/new-cache-for-this-run \
  UV_PYTHON_DOWNLOADS=never UV_DEFAULT_INDEX=https://pypi.org/simple \
  /absolute/path/to/uv lock --upgrade --python /absolute/path/to/python \
  --exclude-newer 2026-06-24
# Repeat with restored inputs, through both sides, then flush events
kill -TERM "$pid"
wait "$pid"
node server.cjs freeze /tmp/responses
sha256sum /tmp/responses/manifest.json
```

Archive the frozen directory. Publish it with the proxy source and manifest
digest so independent runs can serve the same bytes. Freeze sorts records by
their request key. At startup, replay verifies the manifest digest, encoded
lengths and SHA-256 of every blob. Keep the directory read-only during replay.

## Time only uv

Run replay and uv in the same isolated network namespace with only loopback up.
A proxy setting alone cannot exclude network traffic from build scripts. For
example, where supported, use `unshare -Urn sh` and `ip link set lo up`.
Check the interfaces and routes. Use exactly the same uv command, environment
and certificates as in capture. Never install the test CA. Delete the test
credentials after use.

```sh
SNAPSHOT_SHA=<published-manifest-sha256> node server.cjs replay /tmp/responses 18341 \
    /tmp/replay-tls/cert /tmp/replay-tls/key >trial.jsonl &
```

Start a new proxy process per trial and wait for its ready record before
starting the wall timer. Restore the project and lock. Copy the fixed primed
uv cache for a warm trial, or create an empty cache for a cold trial. After uv
exits and the timer stops, SIGTERM the proxy and wait for it to flush its events.
Discard trials with nonzero proxy exit, a missing summary or any invalid event,
even if uv succeeded. Alternate order across pairs. Measure stock against itself
first to quantify host and proxy noise. Check that cache entries are on the
same side of their freshness deadline in both halves of every pair. Prime a
new common snapshot and rerun pairs that straddle a deadline. Disclose the
prime-to-trial ages and any Age values close to max-age.

To extend a fixture, copy the frozen directory, remove manifest.json from the
copy, capture the new requests and freeze again. Rerun both sides with the new
digest. Preserve the old snapshot.

## Network model

| Parameter | Behavior |
| --- | --- |
| Protocol | TLS, HTTP/2 with HTTP/1.1 fallback |
| Pool | 16 active responses globally across both origins. FIFO queue. |
| Delay | Headers after 20 ms per admitted response, including 304 and HEAD |
| Bandwidth | 4 MiB/s **per active response**, up to 64 MiB/s in aggregate |
| Body | Each encoded chunk of up to 64 KiB is due at 20 ms + cumulative bytes / rate |
| Backpressure | Can delay writes. If a client resumes late it can catch up to that deadline. |
| Cancellation | Removes queued requests. Releases active slots when a stream resets or disconnects. |
| Cache | Preserves Cache-Control, Age and validators. Sets Date at header flush. Shifts Expires by the Date offset. |
| Revalidation | Weak If-None-Match takes precedence over If-Modified-Since |
| Ranges | Full, suffix and single byte ranges. Strong If-Range ETags. Date If-Range falls back to full body. |
| Seed | None. No randomness, congestion, packet loss or modeled connection setup. |

For each representation the recorder fetches a full GET, even for HEAD or range
requests. This can make **capture** costly for large wheels. Encoded bytes are
saved before decompression. A key consists of hostname, exact request target
(including query), Accept and Accept-Encoding. Unhandled Vary dimensions,
authenticated requests, private responses and transient origin errors invalidate
capture. Multi-range requests get the full response. Third-party indexes, Git
traffic and live services used by build scripts are outside this fixture.

The JSONL log records measured admission, header and finish times in ms from the
proxy's monotonic clock, as well as modeled service time and bytes queued into
the response stream. Byte counts exclude framing and TLS and do not prove client
receipt after cancellation. Join event IDs to manifest entries to identify URLs.
Logging is buffered until shutdown. Replay preloads bodies up to 256 KiB. Disk
reads of larger bodies, timer granularity, TLS, event-loop contention and
loopback overhead contribute to real elapsed time.
