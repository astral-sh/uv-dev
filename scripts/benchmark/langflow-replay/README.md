# Replay Langflow’s complete workspace

Can a targeted boto3 upgrade reject dozens of versions without loading each
one’s metadata? Try it on Langflow’s [committed lock](https://github.com/langflow-ai/langflow/blob/88770aee543fbe1106261313777231a764e38bf1/uv.lock).
It has 845 package entries, 19 resolution markers and 57 PyTorch wheel URLs.

**Status.** The metadata probe below demonstrates a conditional reduction
in work. There are no native elapsed times or resolver counts for this input
yet. The package contains the capture recipe. It does not contain a frozen
response snapshot.

## Measure the stock binary first

1. Clone Langflow and check out `88770aee543fbe1106261313777231a764e38bf1`.
   Keep all workspace members and the two explicit source overrides in
   `pyproject.toml`. Check the inputs in the clean tree.

   ```sh
   test "$(git rev-parse HEAD)" = 88770aee543fbe1106261313777231a764e38bf1
   test "$(git hash-object pyproject.toml)" = 38264f42d30c4ef2169c7bbd71a457b2e1d2e4c0
   echo 'c8bfadae74ac669dc65fb3e70b7877d87947b692e38e1019bc4289cb188bd9b1  uv.lock' | sha256sum -c
   ```

2. Use stock uv at `3f339bd8176a51e7cc1d810b81a0dac46e79b722`,
   Rust 1.100.0, the release profile and CPython 3.14.0. Record the build
   commands, host, image and interpreter digests. Use
   `--exclude-newer 2026-10-21T00:00:00Z`. The latest of the 8,541 upload
   times in the lock is September 24. A changed cutoff alone permits reuse
   of locked versions and forks on a targeted upgrade in [this revision of uv](https://github.com/astral-sh/uv-dev/blob/3f339bd8176a51e7cc1d810b81a0dac46e79b722/crates/uv-lock-operations/src/validated_lock.rs#L249-L254).
3. Run the [replay checks and capture](replay/README.md). Include cold runs,
   stock primes, warm runs and separate diagnostics in capture. Freeze the
   union of responses requested by either binary. Keep the snapshot and
   its digest with the results.
4. Run the [paired timing suite](pairs/README.md) in a network namespace
   with loopback only. Start from [the example spec](pairs/langflow-example.json).
   Screen each operation separately.

| Operation | Initial lock | Purpose |
| --- | --- | --- |
| `--upgrade-package boto3` | Committed | Expose any conflict with the preferred Aiobotocore |
| `--upgrade-package aiobotocore` | Committed | Control that lets the botocore cap change |
| `--upgrade` | Committed | Measure full upgrade without lock preferences |
| Fresh lock | Absent | Compare search direction and fork formation |

For each marker partition, check when the Aiobotocore cap appears on the
trail, how many boto3 versions uv actually tries and whether it moves the
cap first. A stock solve that avoids this conflict would make a useful
control. Compare priming traffic and timed traffic separately. Keep ordinary
PyPI-only controls on the same simulator revision.

## Why this input is worth screening

The interval-skipping prototype is **withdrawn**. Its conditional metadata
counts below can help identify workloads. They don't establish a safe
optimization or a speedup.

Langflow Base requires Aiobotocore >=3.7,<4. Its AWS extra and the Amazon
bundle both allow boto3 >=1.34.162,<2. In the lock, Cuga's boto3 edge
doesn't apply on Python >=3.14.

| If uv selects | botocore cap | Newer boto3 releases excluded by that cap | Origin reads in reduced walk | Trial bytes hashed |
| --- | --- | ---: | ---: | ---: |
| [Aiobotocore 3.8.0, as locked](https://github.com/aio-libs/aiobotocore/blob/3.8.0/pyproject.toml) | <1.43.47 | 70 | 71 → 3 | 459,460 |
| [Aiobotocore 3.9.2](https://github.com/aio-libs/aiobotocore/blob/3.9.2/pyproject.toml) | <1.43.107 | 10 | 11 → 1 | 65,710 |

In this walk, each parent wheel's sidecar digest proves a bound on its
botocore dependency. Several parents can then share a weaker dependency
bound. The exclusions are conditional on a cap. Keep every certified parent
selectable if the cap is lifted.

To reproduce the table, [capture the certificate fixture](https://github.com/astral-sh/uv-dev/tree/abc848510dbed7708bf20b3c840bfb4c1b9b976f/scripts/benchmark/certified-intervals).
From that directory, with the same `data` path, emit the results for these
two caps. The substitution changes only the choice of rows printed.

```sh
report=$(mktemp --suffix=.mjs)
sed 's/29, 36, 56, 62, 75, 116/46, 106/' prove.mjs > "$report"
node "$report" check "$data"
rm "$report"
```

## What was tested

The offline test runs the published server’s capture, freeze and response
handlers in memory. It serves a synthetic wheel, overlapping ranges, a
redirect, HEAD, a missing sidecar, conditional 304s and a 416. It checked
all 57 PyTorch wheel URLs and the corresponding sidecar paths. It
rejected mismatched bytes in overlapping ranges, invalid revalidations,
credentialed requests and replay misses.

| V8 test with adapters | Result |
| --- | --- |
| PyTorch round trip | 325 assertions, 12 origin calls, zero replay fetches |
| Base replay model | 13,160 assertions |
| Pair runner | 8,851 assertions |

The socket, TLS, overlay and uv tests still require a Linux host. In
particular, actual CDN headers and support for strong range validators must
be checked during capture.

## Provenance

This standalone suite extends the shared PyPI replay v2 and paired runner
v2. Their SHA-256 release prefixes are `96bb0ee946be8f0f` and
`bcada0ecdb6e48cf`. It incorporates the runner’s queued HTTP/2 HEAD
cancellation fix. The round-trip test reuses the memory transport from
Airflow workspace transport `13de5a8296f18a95`. The additions are exact
PyTorch request capture, consistency checks across responses, seed freshness
tracking for the new hosts and the restored Langflow workload.

| Distributed file | SHA-256 |
| --- | --- |
| replay/SHA256SUMS | `8240e0c496902324b9a7b9a85e6f583b03b2a889992a235317c06e43b6ddedb2` |
| pairs/SHA256SUMS | `d171b72eb22f9660549421b1299318fc90185027ee7395c88501e4f0df4211b5` |
