# Prefetching short backtracks

**Ungraded.** The patches are uncompiled. There are no paired uv wall times. VM allocation failed, so the only executed tests use finite solver models and an in-memory request simulator. They help choose what to test with uv.

Two changes are worth measuring together first. Wait for a **new release** before starting a prefetch batch. Use the existing experimental **adjacent** predictor to read one release ahead on a downgrade. The more complex range predictor on this branch adds less than 1% median improvement to that pair on the hardest Langflow scenario, and sometimes loses to it once requests compete for bandwidth.

## Three ways to predict the next read

| Replay policy | uv-dev revision | Trigger |
|---|---|---|
| stock | [3f339bd](https://github.com/astral-sh/uv-dev/commit/3f339bd8176a51e7cc1d810b81a0dac46e79b722) | uv starts batches after five distinct versions |
| defer | [7bf0f5a](https://github.com/astral-sh/uv-dev/commit/7bf0f5a404f2f9c5a2241f9d08ddb4850dba6e31) | If the threshold is reached on a repeated choice, wait for a new choice |
| adjacent | [92149e1](https://github.com/astral-sh/uv-dev/commit/92149e157a7ce44b93051ba8241d6a57806edcf3) | Another contributor's private sidecar prediction, starting on the first downgrade and continuing on a demand hit |
| pair | [adff984](https://github.com/astral-sh/uv-dev/commit/adff984d827887c4ff7118d54747967346e0e09a) | Adjacent plus deferred batches |
| rangeAdjacent | [4127ac7](https://github.com/astral-sh/uv-dev/commit/4127ac7db7c592ad8d47cd5fda171d91f15f6c58) | Adjacent plus range prediction |
| checked | [8087ecf](https://github.com/astral-sh/uv-dev/commit/8087ecf751b17d00dfaf181d5e15f4b5ee6cdc86) | All three, with a final check of the parent's most recent range |

**Why defer?** uv can backtrack just as the batch becomes due. On the sequence 25, 24, 23, 22, 21, 24, stock uses its first batch to prefetch 24 through 20. Waiting until uv tries 20 lets the same batch cover 20 through 16.

**Why predict before the solver decides?** A pre-visit can receive a client's metadata while the solver is busy with other names. If the client requires a runtime outside that runtime's last observed range, launch a private read of the previous compatible client. Repeat on another mismatch for up to three releases. Leave four of the eight unclaimed-response slots available for demand-driven predictions.

These are scheduling hints. Ranges can come from different forks. The predictor adds no incompatibilities, changes no priorities and never asks for a new package name. It reuses the experimental sidecar guard, including hash, wheel, Python and capacity checks. Track single intervals only after observing a wait of at least 4 ms. Only slow metadata responses initiate scans. The 4 ms threshold and three-release limit are experimental choices.

## What helped, and what it cost

**All times below are simulated milliseconds.** Cold uses a shared 10 MiB/s link. Warm uses a copy of the exact stock request set as cache hits, with 0.05 ms per hit. Both charge 0.01 ms per non-root search. Neither charges for the new code's CPU. Each row is a full upgrade in a [projected registry](SOURCES.md).

| Registry and tag | Attempts | Cold stock | Defer | Adjacent | Pair | Checked | Cold requests, stock → checked | Warm stock → checked |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| sparse v0.6.5 | 1326 | 2732 | 2692 | 2613 | 2579 | 2539 | 526 → 531 | 14.99 → 14.63 |
| sparse v1.0.18 | 499 | 3439 | 3439 | 3426 | 3426 | 3426 | 714 → 715 | 6.06 → 6.06 |
| interior v0.6.5 | 1668 | 3436 | 3351 | 3110 | 3027 | 2989 | 668 → 659 | 19.60 → 18.89 |
| newer v0.6.5 | 1241 | 3772 | 3687 | 3365 | 3283 | 3237 | 702 → 694 | 15.87 → 15.07 |
| dify 0.9.0 | 347 | 2213 | 2213 | 2233 | 2233 | 2236 | 466 → 467 | 3.84 → 3.80 |

Three limits matter for choosing a patch.

- **Size of the project alone predicts little benefit.** Sparse v1.0.18 is the slowest stock case on that registry with shared bandwidth. The pair saves only 13 ms of modeled service. In contrast it saves 409 ms on interior v0.6.5, which makes over three times as many attempts.
- **Common cases can lose.** Dify 0.9.0 full upgrade starts one extra transfer and loses 23 ms. Across 72 Dify workloads, checked helps one, hurts 15 and ties on 56 on the shared link.
- **Warm overhead remains unknown.** On newer v0.6.5, the latency guard suppresses every range scan, but still times 764 listings and 343 metadata calls. Adjacent starts four network reads and cancels them before body transfer. Measuring disk, CPU, revalidation and actual cancellation is essential.

A holdout with different dependency structure points to an algorithmic change first. On Dandi + Selenium, changing proxy and ancestor priorities reduces demanded release pairs from 634 to 12. With equal-cost empty responses, that takes 38 rounds down to 12. All three prefetch changes together save one further round there. On the unsatisfiable AWS arm the priority change saves no reads, but prefetch takes 44 rounds down to 34.

<details>
<summary>How dependent are these results on the assumed payloads?</summary>

I repeated the tail experiment with 24 deterministic sets of payload sizes. Here optional reads are further restricted to releases with a single verified Python-compatible universal wheel in the frozen PyPI archive. Availability of hashed PEP 658 sidecars remains an assumption.

On newer v0.6.5 full upgrade, checked saves 10.65–13.38% of modeled service at 10 MiB/s. Relative to the simpler pair, the median saving is 0.96% and checked loses in 4 of 24 scenarios. At 1 MiB/s it loses to the pair in 9 of 24. On sparse v0.6.5 with that narrower link, checked is even slower than stock in 8 of 24. These are sensitivity ranges. They don't measure timing uncertainty.

An earlier predictor looked for incompatible versions and spent bandwidth unnecessarily when the solver could have changed the child. Requiring disjoint ranges fixes a 9.5% regression in a no-backtracking example. A separate test pins the parent after a scan starts. Rechecking its latest range prevents a wasted read there. See test.cjs.

</details>

[Replay instructions](REPLAY.md) · [Per-case evidence and regressions](results) · [Unexecuted native checks](NATIVE.md)
