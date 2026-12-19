# Reproduce the model results

Node 22+, no npm dependencies. Run from this directory. Point the four environment variables at local clones of the sources in [SOURCES.md](SOURCES.md). Only the newer registry and the sensitivity run require PYPI_DATA. Only the wheel holdout requires PYPI_DEPS_DB.

```sh
export DIFY=/path/to/dify
export LANGFLOW=/path/to/langflow
export PYPI_DATA=/path/to/pypi-data
export PYPI_DEPS_DB=/path/to/pypi-deps-db
node test.cjs

out=$(mktemp -d)
for k in dify sparse interior newer wheels
do
    node replay.cjs "$k" > "$out/$k.jsonl"
    node replay.cjs "$k" '{}' csv | diff "results/$k.csv" -
done
for k in sparse interior newer
do
    node replay.cjs "$k" "$(cat sensitivity.json)" > "$out/$k-sensitivity.jsonl"
    node replay.cjs "$k" "$(cat sensitivity.json)" csv | diff "results/$k-sensitivity.csv" -
done
cp results/JSONL.sha256 "$out"
(cd "$out" && sha256sum --check JSONL.sha256)
```

An alternative to supplying the clones is a BLOBS directory containing the raw Git blobs named by their IDs, and a WHEELS directory containing the JSON buckets named as in the archive. The reader verifies every blob it uses and each selected package's wheel record.

For a single case and four policies, under tighter network constraints, use the settings below.

```sh
node replay.cjs interior '{
  "tags":["v0.6.5"], "upgrades":[null],
  "scenarios":["shared","narrow","warm"],
  "policies":["stock","adjacent","pair","checked"],
  "simulation":{"slots":8}
}' csv
```

To test a solver interaction on that case, add `"solver":{"guard":"frontier","minKeep":16,"lost":true,"wake":"current"}`. When the solver changes, the prime still uses the unchanged stock trace. Wheel models take a named map of solver options in `solvers`, with defaults shown in matrix.cjs.

## Reading the output

CSV deltas are candidate minus stock in simulated ms, after draining regular work. Negative is better. The work columns following stock bytes are for the checked policy. Timers count intervals timed. Predictions count private reads initiated by range mismatches. Unused includes regular and optional metadata requests which the solver never demanded. Canceled bytes count actual service before shutdown. The JSONL output adds all counters for every ablation, per solve.

Attempts include revisits and the root. Solver pairs include the root and virtual packages. For the wheel CSV, pairs counts distinct demanded base or extra-payload releases, merged across aliases, excluding the root and proxy wrappers.

## Request costs

| Parameter | Default |
|---|---|
| Operation order | Solver discovery order. Pre-visit before reprioritization. Immediate polling of submitted tasks, no bounded-channel delay |
| Admission | One pool of 50 FIFO slots for listings and metadata. A private read needs two free slots and occupies one |
| Latency | 20 ms per network response |
| Rounds profile | Zero-byte responses and zero solver CPU |
| Shared profile | 10 MiB/s divided equally among responses ready to send their body. Log-uniform synthetic lengths, centered on 64 KiB per listing and 8 KiB per metadata response, bounded at ¼ and 4× those values. Stable hash of seed and resource key. Seed 0 unless overridden |
| Narrow profile | Shared profile at 1 MiB/s |
| Warm profile | Stock-primed, fresh cacheable responses. Unlimited concurrent local hits. Zero revalidation. Any new network request pays latency |
| Transport failures | None. Every listing and metadata request succeeds. Assumes compatible wheels throughout. Only private prediction additionally skips prereleases |
| Tie order | Admit the next queued jobs, then run callbacks of simultaneously completed responses in admission order |
| Shutdown | Drop unclaimed private receivers, keep bytes already transferred, and drain regular work. A later read can reuse a completed download via cache |
| Unmodeled costs | Interpreter, TLS, HTTP implementation, parsing, cache writes, source builds, marker forks, preference validation and the predictor's clocks, scans and allocations |

## Checks that actually ran

I executed the JavaScript in V8. For the CLI I supplied in-memory replacements for filesystem, subprocess and hash APIs. Git and Node themselves were unavailable. I checked 87 source blobs against Git object IDs and used the checksummed wheel records. Corrupt input was rejected. All keep-preference cases reproduced the source lock closures. The wheel model checks every selected dependency, reachability and satisfiability. All normalized selections agree between its two solver policies.

test.cjs checks the service loop against closed-form completion times, transferred bytes, shared downloads, cancellation, stale ranges and a cold conflict with useful overlap. I repeated the entire default replay from the CLI and checked every output counter against the directly executed functions.

I also compared with an [independent implementation](https://github.com/astral-sh/uv-dev/blob/d0cbcdf4c6e4e69ee51c6df38c3ba86f82aa78f4/scripts/retained-prefetch/langflow/simulate.mjs). With matched latency, zero byte cost and matched tie order, all 308 stock and defer results agreed in requests and drained times. Changing only the order of callbacks at identical timestamps changed 126 times. None of the v0.6.5 times changed. Sub-response differences here warrant little weight.

Run this comparison against a separate uv-dev checkout at d0cbcdf4c6e4e69ee51c6df38c3ba86f82aa78f4.

```sh
node cross-check.mjs /path/to/checkout/scripts/retained-prefetch/langflow
```
