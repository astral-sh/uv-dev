# Replaying Dify with an empty Git cache

This optional overlay extends the registry simulator v2 for
langgenius/dify@8e8a3c54145f9d3d66388e53ba4c2d2602ddd10d/api.
Its lock pins asukaminato0721/flask-restx at
27758e26f8f740d7525d5039c51a9e524b6e2b68. Keep that URL and the full workspace.

A cold solve can check for static metadata on GitHub before invoking Git.
There is no pyproject.toml at this commit. Record its actual 404 as well as
the ref advertisement, negotiation and pack. A PyPI-only or local bare mirror
fixture would miss some of these requests or transfer costs.

## Install and check

Put the overlay files in a directory separate from the v2 release.
From the overlay directory, run on Linux with Node 22.16.0 and OpenSSL 3.
Use Git 2.51.0 in PATH and record its TLS backend and build options.

```sh
sha256sum -c SHA256SUMS
node install.cjs /path/to/pristine/v2 /path/to/new-directory
cd /path/to/new-directory
sha256sum -c SHA256SUMS
node test.cjs
node dify-test.cjs
timeout -k 5 60 node smoke.cjs
timeout -k 5 120 node dify-smoke.cjs
```

Run smoke tests with only loopback available. The Git smoke test creates a
temporary repository and TLS origin. It exercises initial and repeated shallow
fetches with Git protocols v0 and v2. It then shuts down the origin, repeats
the fetches through replay, runs git fsck, and compares the commit, blob,
request keys and byte counts. Only its capture subprocess uses a preload to
redirect upstream to loopback. Do not load that file in real benchmarks.

## Capture and time

Follow README.md from v2 for certificate creation, two-sided capture, freeze,
verification, trial isolation and timing. Start with new short-lived
certificates made by this overlay's cert.sh. The example below replaces v2's
client command. The project, lock and cache should already be restored.
Record the exact interpreter patch version, uv revisions and Git version.

```sh
cd /full/dify/checkout/api
env -i PATH="$BENCH_PATH" HOME="$BENCH_HOME" LANG=C.UTF-8 TZ=UTC \
  https_proxy=http://127.0.0.1:18341 http_proxy=http://127.0.0.1:18341 \
  SSL_CERT_FILE="$CA" GIT_SSL_CAINFO="$CA" GIT_TERMINAL_PROMPT=0 \
  GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
  GIT_CONFIG_COUNT=2 \
  GIT_CONFIG_KEY_0=protocol.version GIT_CONFIG_VALUE_0=2 \
  GIT_CONFIG_KEY_1=transfer.advertiseSID GIT_CONFIG_VALUE_1=false \
  UV_CACHE_DIR="$TRIAL_CACHE" UV_DEFAULT_INDEX=https://pypi.org/simple \
  UV_PYTHON_DOWNLOADS=never \
  "$UV_BIN" lock --upgrade-package unstructured --python "$PYTHON_312" \
    --exclude-newer 2026-09-10
```

Keep the GitHub fast path enabled and the cold cache entirely empty.
During untimed capture, repeat cold, priming, warm and diagnostic commands
for both binaries. A different negotiation or a newly requested route during
replay invalidates the pair. Capture missing data separately, freeze again,
and rerun both sides. Inspect any surprising miss before widening this fixture.
Inspect real capture logs to confirm whether uv used Git on this particular
workload. Some trials may satisfy the dependency without a fetch.

## Requests and response costs

PyPI keys and responses are unchanged. The only additional routes accepted
are public Smart HTTP reads for this repository, the exact commit SHA API read,
and the raw manifest lookup at the pinned commit. Authentication, cookies,
receive-pack, redirects and unrelated URLs are unsupported. Use an isolated
anonymous environment and keep the credentials temporary and local.

The fixture key records the method, all variable headers sent to a Git origin
(including Git-Protocol and content coding), and SHA-256 of the exact POST
bytes. Chunk boundaries do not affect the key. Uploads over 8 MiB are rejected.
Unlisted headers are absent on the upstream request. Response cookies are
discarded. Git transcript storage includes anonymous no-cache and no-store RPC
results for this public repository. Those headers remain intact on replay.

Capture verifies Smart HTTP status and media type. Replay returns encoded
bytes with the same delays, queuing, cancellation and pacing as v2.
The clock for modeled service starts after receipt of the negotiation body.
As in v2, uplink transmission has no modeled delay. The log includes uploadBytes
for POSTs in addition to queued response bytes. Git origins use schema 3.
The v2 freshness guidance still applies to cacheable reads. Exempt the uncached
Git RPCs when checking time to cache expiry.

Native Git/TLS smoke tests and end-to-end uv timings were unavailable when
this overlay was authored. Run the checks above before using it for grading.
