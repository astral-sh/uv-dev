# Benchmark a change to uv's resolver

**Start with stock uv against itself.** Use the [Dagster configuration](pairs/dagster-example.json)
for a PyPI-only source graph. The [Dify configuration](pairs/dify-example.json) adds
replay for its pinned Git dependency. Both configs are templates. You must supply
binaries, a project checkout, an interpreter and a captured response snapshot.

The proxy leaves the registry and artifact URLs in the real lockfile intact.
It queues the requests uv actually makes. A missing response invalidates the
whole group. Timed runs use only loopback. There is no origin fallback.

## Choose the server

| Server | Supports | Capture and replay instructions |
| --- | --- | --- |
| `pypi/` | Anonymous reads of PyPI indexes and artifacts | [PyPI protocol](pypi/README.md) |
| `dify/` | PyPI plus the pinned flask-restx Git dependency, in the same queue | [Git protocol](dify/DIFY.md) |

Both servers are ready to test. They include a fix for HTTP/2 HEAD cancellation
while waiting for a response slot. The unpatched inputs under `inputs/` are
provided solely to reproduce these installations. Instructions in component
READMEs about constructing a new installation are optional.

The [source inventory](source-inventory.json) pins eight actual lockfiles. It
counts lock entries and lists non-PyPI sources found in each file. It cannot
predict every host a new resolution or a build script might contact.

## Check the installation

Use Linux, Node.js 22.16.0, OpenSSL 3 and the Git version you intend to pin
for capture and replay. No npm packages are required.

```sh
for dir in pypi dify pairs capacity inputs/*; do
    (cd "$dir" && sha256sum -c SHA256SUMS) || exit 1
done
node pypi/test.cjs
node dify/dify-test.cjs
node pairs/test-pairs.cjs
node pairs/test-resets.cjs "$PWD/pypi"
node pairs/test-resets.cjs "$PWD/dify"
node capacity/test.cjs
```

Before capture, smoke-test the real transports with only loopback available.

```sh
timeout -k 5 60 node pypi/smoke.cjs
timeout -k 5 60 node dify/smoke.cjs
timeout -k 5 120 node dify/dify-smoke.cjs
```

Then follow the [paired runner guide](pairs/README.md), including its namespace
setup and overlay smoke tests. Load the fixture and restore inputs outside
the timer. Use the same primed snapshot for both halves of a warm pair.
A warm result depends on *which operation* primed that snapshot. Report this
with the timings.

## Interpret a trial

* Compare paired wall times in milliseconds. Use stock-against-stock pairs
  from the same machine to assess noise.
* Inspect requests, cancellations, queue occupancy, transfers and revalidation
  in the JSONL log. The [capacity analysis](capacity/README.md) bounds what
  scheduling alone could save on those requests.
* Modeled per-response service time excludes queuing. Adding service times
  double-counts concurrent transfers.
* Count solver work in separate diagnostic runs. Review output locks and
  failures before treating a timing difference as an improvement.

## Validation status

The HTTP and queue model, HEAD reset simulations, pairing logic and Git key
tests have run in V8 with mocked host facilities. Transport, filesystem overlay
and real uv smoke tests remain unverified. No registry snapshot, end-to-end
timings or performance claims are included.
