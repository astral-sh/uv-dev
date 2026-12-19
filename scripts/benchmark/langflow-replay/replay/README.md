# Capture and replay a Langflow lock

Capture the union of requests made by all binaries before starting the timer.
Use a new TLS certificate and a new fixture for this extension.

This benchmark proxy leaves the PyPI hostnames, HTTPS scheme, sources, lock
digest, uv cache keys, and client connection pool intact. Capture sends
anonymous requests to PyPI and the two PyTorch hosts listed below. Replay serves verified
bytes from disk and has no upstream fallback.

## Quick check

Use Linux, Node.js 22.16.0 and OpenSSL 3. Record the actual versions.
Run from this directory.

```sh
sha256sum -c SHA256SUMS
node test.cjs
node test-torch.cjs
timeout -k 5 60 node smoke.cjs
```

The offline smoke test generates its own certificates and 4 MiB object. It
checks both ALPN protocols, CONNECT, conditional HEAD/GET, range contents,
concurrency, pacing deadlines, stream cancellation and rejection of cache misses.
It requires only loopback access. Run this test before relying on timings.

## Capture once for both binaries

Create a fixture on a machine with direct PyPI and PyTorch access. Use throwaway project
copies and a sanitized environment. Do not provide credentials. Use one proxy
per fixture directory. Point both uv binaries at the same proxy in turn, using
the initial lock and an empty uv cache each time. Also capture priming and warm
trials and any different requests from the diagnostic binaries. Record the
project, lock, interpreter, uv build, cutoff, options and exact command.

```sh
sh cert.sh /tmp/replay-tls
node server.cjs capture /bench/frozen-langflow 18341 /tmp/replay-tls/cert /tmp/replay-tls/key >capture.jsonl &
pid=$!
# Wait for the ready record. In another terminal run the following from
# a disposable copy of the clean source tree. Start with the committed lock.
# Substitute the same absolute paths in ../pairs/langflow-example.json.
capture=$(mktemp -d)
mkdir "$capture/home" "$capture/tmp"
proxy=http://127.0.0.1:18341
env -i PATH=/usr/local/bin:/usr/bin:/bin LANG=C.UTF-8 TZ=UTC \
  HOME="$capture/home" TMPDIR="$capture/tmp" XDG_CONFIG_DIRS="$capture/home/no-system-config" \
  GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_TERMINAL_PROMPT=0 GIT_ALLOW_PROTOCOL=file \
  RAYON_NUM_THREADS=4 UV_CONCURRENT_DOWNLOADS=16 UV_CONCURRENT_BUILDS=4 UV_CONCURRENT_INSTALLS=4 \
  HTTPS_PROXY=$proxy HTTP_PROXY=$proxy https_proxy=$proxy http_proxy=$proxy \
  SSL_CERT_FILE=/tmp/replay-tls/ca.pem UV_CACHE_DIR="$capture/cache" UV_NO_PROGRESS=1 \
  UV_PYTHON_DOWNLOADS=never UV_DEFAULT_INDEX=https://pypi.org/simple \
  /bench/bin/stock/uv lock --python /bench/cpython-3.14.0/bin/python3.14 \
  --exclude-newer 2026-10-21T00:00:00Z --upgrade-package boto3
# Restore the input and repeat with each binary, first with empty caches,
# then with copies of the stock prime. Include diagnostic binaries.
# In the server terminal, flush events and check its exit code.
kill -TERM "$pid"
wait "$pid" || exit 1
node server.cjs freeze /bench/frozen-langflow
sha256sum /bench/frozen-langflow/manifest.json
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
SNAPSHOT_SHA=<published-manifest-sha256> node server.cjs replay /bench/frozen-langflow 18341 \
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
| Pool | 16 active responses globally across all four origins. FIFO queue. |
| Delay | Headers after 20 ms per admitted response, including 304 and HEAD |
| Bandwidth | 4 MiB/s **per active response**, up to 64 MiB/s in aggregate |
| Body | Each encoded chunk of up to 64 KiB is due at 20 ms + cumulative bytes / rate |
| Backpressure | Can delay writes. If a client resumes late it can catch up to that deadline. |
| Cancellation | Removes queued requests. Releases active slots when a stream resets or disconnects. |
| Cache | Preserves Cache-Control, Age and validators. Sets Date at header flush. Shifts Expires by the Date offset. |
| PyPI revalidation | Weak If-None-Match takes precedence over If-Modified-Since |
| PyPI ranges | Full, suffix and single byte ranges. Strong If-Range ETags. Date If-Range falls back to full body. |
| Seed | None. No randomness, congestion, packet loss or modeled connection setup. |

For each PyPI representation the recorder fetches a full GET, even for HEAD or range
requests. This can make **capture** costly for large wheels. Encoded bytes are
saved before decompression. A key consists of hostname, exact request target
(including query), Accept and Accept-Encoding. Unhandled Vary dimensions,
authenticated requests, private responses and transient origin errors invalidate
capture. Multi-range requests get the full response. The PyTorch routes use exact request capture as described below.

## PyTorch wheels and listings

Both the TLS proxy and the runner accept the following additional origins.

| Origin | Allowed paths |
| --- | --- |
| `download.pytorch.org` | CPU listings for torch and torchvision, CPU wheels for either project, and their metadata |
| `download-r2.pytorch.org` | The corresponding wheels and metadata |

Each distinct GET, HEAD, Range or conditional request has its own record.
Keys preserve the encoded filename, method and sorted end-to-end request
headers, including User-Agent. If the origin ignores a Range request, the
trial transfers the full recorded response. A 206 transfers only the bytes
in that response. Replay preserves validators, Content-Range and length, and
leaves Accept-Ranges absent when the origin omits it.

Freeze and replay startup check consistency across requests for the same
resource, grouped by the union of captured Vary dimensions. Partial data
requires a strong ETag. Freeze compares overlapping bytes even when only
ranges were requested. A 304 needs a matching representation and validator.
Redirects are recorded and followed by the client. Date and Expires are
rebased as in the table. For a response with just Last-Modified, the pinned
uv private cache applies a ten-minute heuristic lifetime.

A new Range, User-Agent, source or validator may invalidate a trial.
Unsupported routes, unknown headers, private responses, transient errors or
unverifiable partials fail closed. If extending a fixture reveals a changed
entity, recapture from scratch for both binaries. Other indexes, Git traffic
and live build services are outside this fixture.

## Read the request log

The JSONL log records measured admission, header and finish times in ms from the
proxy's monotonic clock, as well as modeled service time and bytes queued into
the response stream. Byte counts exclude framing and TLS and do not prove client
receipt after cancellation. Join event IDs to manifest entries to identify URLs.
Logging is buffered until shutdown. Replay preloads bodies up to 256 KiB. Disk
reads of larger bodies, timer granularity, TLS, event-loop contention and
loopback overhead contribute to real elapsed time.
