# Start overlapping sidecar reads after the first download

**Status.** No native evaluation. The numbers below are outputs of an
event model. They do not establish that either patch makes uv faster.

The model suggests one experiment worth timing. In a cold walk, a validated
sidecar body arrives before the solver can reject the release. Start the
next optional read when demand advances. In a stock-primed walk, the
same evidence is absent and the prediction stays off.

[Compare the scheduling patch with stock](https://github.com/astral-sh/uv-dev/compare/3f339bd8176a51e7cc1d810b81a0dac46e79b722...85381c3e9a667bfc727a28918b944f15023631fa).
The [combined revision](https://github.com/astral-sh/uv-dev/compare/3f339bd8176a51e7cc1d810b81a0dac46e79b722...cc07ecc286bb1adcf4a266f9bcfb60904a7ced84)
also checkpoints the record of dependency edges across marker forks.

## What the model shows

Each cell gives **modeled ms / origin requests** for sidecar work.
The same fixed decision sequence runs under each policy. “Original”
starts predicting on the second choice, without checking for network
traffic. “Network-aware” also permits a later start in the first batch.

### Empty sidecar cache

| Demand sequence | Stock | Original | Network-aware |
| --- | ---: | ---: | ---: |
| 61-choice boto3 walk | 307.91 / 110 | 263.88 / 110 | 263.91 / 110 |
| Five Dagster AWS rejections | 127.17 / 5 | 86.59 / 6 | 86.60 / 6 |
| Irregular child pins | 1425.21 / 240 | 1461.73 / 244 | 1461.87 / 244 |
| 512 single-choice packages | 694.13 / 512 | 694.13 / 512 | 694.20 / 512 |

The 61-choice walk makes 110 reads because stock batches prefetch later
versions and uv drains ordinary requests before exiting. The network-aware
policy runs those reads earlier. In the five-choice case it also downloads
an unused sixth sidecar, adding 1,070 bytes. In the irregular case the
child pin moves three versions per step. Predicting adjacent releases
delays demanded traffic and adds 26,282 bytes.

### Identical stock-primed sidecar caches

Prime with every completed stock read, including overfetch. Start a new
client for each run and treat those cached bodies as fresh.

| Demand sequence | Stock | Original | Network-aware |
| --- | ---: | ---: | ---: |
| 61-choice boto3 walk | 15.70 / 0 | 15.47 / 0 | 15.70 / 0 |
| Five Dagster AWS rejections | 26.50 / 0 | 26.41 / 1 | 26.50 / 0 |
| Irregular child pins | 38.95 / 0 | 39.33 / 6 | 38.97 / 0 |
| 512 single-choice packages | 128.05 / 0 | 128.05 / 0 | 128.05 / 0 |

The original patch sometimes overlaps useful disk reads. The network
check gives up that benefit and avoids requests for versions outside
the primed set. Warming only the selected versions gives different
results and appears separately as `attained` in results.json.

### When do the two parts of the rule matter?

* A cold root followed by twelve unrelated cached two-choice searches
  creates six unused predictions under the original rule. Checking for
  *any* network traffic makes the same mistake. Checking for a download
  on the same package and index keeps those slots free for the later cold
  walk (313.86 → 292.34 modeled ms, 117 → 111 requests).
* If just the first two releases are cached, checking only on the
  second choice misses the start of the cold walk. Checking again after
  the first miss saves one round trip (264.47 → 242.67 modeled ms).

## Inputs and assumptions

| Parameter | Value |
| --- | --- |
| Response | 20 ms to headers, then 4 MiB/s per response |
| Wire bytes | Identity encoding, queued in chunks up to 64 KiB |
| Slots | 16 FIFO, including local cache reads. Four for the irregular case |
| Disk | 0.05 ms per cached metadata response |
| Solver | 0.25 ms per visit |
| Prediction cost | 0.02 ms of solver time per hint offered |
| History cost | 0.001 ms per query and 0.002 ms per downloaded result |
| Cancellation | Close unused predictions at solver return, then drain ordinary work |

These CPU and disk costs are assumptions. The history cost for a result
occupies its response slot. The model permits these costs to overlap. uv’s
local executor and lock contention could serialize them. A prediction can
be dropped if fewer than two slots are free. Requests enter the model in
solver order, without dispatch delay. It omits index lookups, builds,
errors, revalidations, fork creation and competing commands.

* The boto3 path follows the **conditional** rejection walk in the
  [Aiomoto metadata study](https://github.com/astral-sh/uv-dev/tree/ad59c07f5cc557a4cd692667eecb767177ba0d1d/scripts/benchmark/certified-intervals).
  It uses exact sizes for releases 1.43.116 down to .0.
* In the [restored Dagster workspace](https://github.com/dagster-io/dagster-open-platform/blob/dc5e7b4bb3873c4120a6f92f7960531291bef3f7/pyproject.toml),
  dagster-aws is unpinned. Each of the five newest stable wheels before
  the June 25 cutoff (.10 through .6) pins a different version of core
  above the locked 1.12.18. Model a walk that rejects those five and
  spends 25 ms on unrelated work. uv tries reprioritization after five
  counted conflicts. A manual backtrack could release the anchor, or
  another active requirement could keep it pinned.
* For a control, upgrade dagster-pandas after selecting the preferred
  dagster-gcp. Its [exact pin](https://github.com/dagster-io/dagster/blob/1.12.18/python_modules/libraries/dagster-gcp/pyproject.toml)
  can avoid the walk entirely. The patch then queries no history and
  makes no prediction.
* Dagster sizes and digests come from the fleet’s authenticated 99-wheel
  fixture (expanded catalog SHA-256 `921b08be0301efe46d3948e91c1123a2e2122e2ee269f6d9379a9db1f37aa66e`).
  I also checked the metadata digests against accessible PyPI release
  JSON for .10 and .7. Actual sidecar availability, advertised hashes
  and HTTP policy for each wheel need to be checked in fixture capture.
* The other cases are synthetic. In the wide ordinary control each of
  the 512 packages has a 6,571-byte body.

## Cost and uncertainty

In the ordinary cold control, the new history performs 512 writes and
8,056 key comparisons even though the resolver never backtracks. After a
stock prime the same control takes no history locks. A stale hint in a
reused client can still cause an unused download on a cached walk.

Varying header latency (1–80 ms), transfer size (25% or 100%), history
size (1–32 keys), and CPU overhead (0–200 μs), the 61-choice cold walk
improves over the stock model in 92 of 96 configurations. The irregular
walk improves in 8 of 96 and loses up to 173 modeled ms. These are
sensitivity checks on chosen sequences. They do not estimate the
incidence of either pattern in real projects.

## Reproduce

Run `node schedule.mjs` in Node 22 and compare stdout to results.json.
The model runs offline. Its 3,072 seeded checks compare history decisions
against a sorted completion oracle and check prediction budgets and bytes.
For an independent input check, download each pinned sidecar and then
verify the captured bytes offline.

```sh
data=$(mktemp -d)
node check-inputs.mjs capture "$data"
node check-inputs.mjs check "$data"
diff -u results.json <(node schedule.mjs)
```

## Native comparison to run

| Change | Revision in astral-sh/uv-dev |
| --- | --- |
| Stock | `3f339bd8176a51e7cc1d810b81a0dac46e79b722` |
| Original overlap | `f323e7b8947810630c18087d0ec9919770b82926` |
| Network-aware overlap | `85381c3e9a667bfc727a28918b944f15023631fa` |
| Dependency checkpoints alone | `1a3de5a9bc686448660c1851eb81da6c0e40e5b0` |
| Network-aware overlap + checkpoints | `cc07ecc286bb1adcf4a266f9bcfb60904a7ced84` |

The predictor requires a successful sidecar body download for the same
package and index among the 16 most recently downloaded distinct pairs.
A fresh cache hit or a 304 gives no such signal. Optional lookups inspect
only ready version lists. They neither register an index request nor
record a new cutoff. They retain the original spare-capacity, single-wheel,
hash, proxy and source checks. Version selection and conflict accounting
are unchanged. Unused predictions can still populate the cache or produce
authentication and verbose tracing events.

With full checkouts and Python 3.12 available, run the added tests.

```sh
cargo +1.100.0 fmt --all -- --check
cargo +1.100.0 test --locked -p uv-client evicts_the_least_recent_distinct_download
cargo +1.100.0 test --locked -p uv --test it --features test-python metadata_lookahead_
```

The warm-prefix test introduces an uncached parent before two cached
releases. It checks that the parent and cache hits don't trigger a
prediction. After the first cold miss, gated responses require the
predictor to restart. The rest of the
[correctness checks](https://github.com/astral-sh/uv-dev/tree/ff495574bc3cb4460deb03ad4a03f803e3fd7279/scripts/benchmark/resolve-overlap)
and the [paired replay procedure](https://github.com/astral-sh/uv-dev/tree/d09c49cc0c70f26b007af29a971d265e05eb273d/scripts/resolver-replay)
are still required. The [Langflow extension](https://github.com/astral-sh/uv-dev/tree/d110549bbd052d221a22b4e16e45041e72aace7c/scripts/benchmark/langflow-replay)
adds both PyTorch origins needed by its complete restored lock.
