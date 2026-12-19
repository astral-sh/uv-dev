# Resume speculative downloads only if the resolver needs older releases

**Ungraded under v1.** No measured uv elapsed times or native work counts are available. The model predicted no speedup with uncongested parallel transfers, even when it eliminated 11 requests. That makes queue contention and time spent waiting for unused requests essential measurements for a native test.

[uv change](https://github.com/astral-sh/uv-dev/compare/3f339bd8176a51e7cc1d810b81a0dac46e79b722...3d11d91ee16d4c34e2ad6de533b66d2b7f289b6d) · [required PubGrub patch](pubgrub.patch) · [model](model.mjs) · [all model results](results.json) · [build and link checks](build.sh)

[Held-out Langflow test](langflow/README.md) · [Run all 550 cases offline](langflow/simulate.mjs)

**The optimization never triggered on the Langflow holdout**, even in the 146 backtracking solves. There is no evidence to recommend merging it.

**Model correction.** The earlier model enumerated the old choice heap when predicting stock prefetch. Stock [enumerates assignments derived at the current decision level](https://github.com/charliermarsh/pubgrub/blob/6449055dabbd4f0d6b8387c06746751dd47d1d8c/src/internal/partial_solution.rs). These results use that iteration order, including index swaps on decision and stable retention on backtrack. This changes modeled times and removes the apparent benefit of requesting siblings earlier.

## One batch from the reduced Dify upgrade

Graphon requires unstructured with five extras, starting at 0.21. The tos storage package pins wrapt 1.16.0. The 24 newer unstructured releases found through Dify's cutoff all declared a requirement for wrapt 2.x. The last permitted release in an ordered prefetch batch is unstructured 0.21.0. If resolution succeeds at the locked 0.21.5, none of the older 0.20 or 0.18 releases will be needed on that branch.

| Stock ordered batch | Candidate |
| --- | --- |
| Enqueue releases down through 0.21.0 | Same requests, same order |
| Enqueue another 11 releases below 0.21.0 | Save the cursor and remaining iteration budget |
| Wait for outstanding requests before returning | Resume the saved batch if demand reaches or passes 0.21.0 |

PubGrub exposes the accumulated constraint at the shallowest backtrack so far. A shallower future jump can invalidate it. uv uses its outer bounds solely for scheduling. Demand selection, version preferences, propagation, explanations and the normal metadata request path are unchanged. Each saved batch retains its source response, environment, Python requirement and permanent constraint. Forks share that snapshot.

The [merged root-bound optimization](https://github.com/astral-sh/uv/pull/8246) permanently omits some releases. The new transitive bound only defers speculation. Checking it *after* candidate selection avoids changing how multiple indexes and prereleases are ranked. Ignoring singleton observations keeps the [ordered fallback for botocore](https://github.com/astral-sh/uv/pull/2452).

## Test results

The JavaScript model ran in V8. Reproduce with `node model.mjs > results.json`. In 100,000 seeded trials of selector rankings, gaps, traversal directions and wheel filters, 4,713 plans paused. In every trial, resuming reproduced the stock request sequence for the batch.

| Reduced scenario | Cold requests | Cold model ms | Revalidation model ms |
| --- | ---: | ---: | ---: |
| dify | 42 → 31 | 556 → 468 | 282.625 → 243 |
| broadTos | 58 → 47 | 684 → 596 | 322.875 → 283.25 |
| noExtras | 42 → 31 | 596 → 508 | 322.625 → 283 |
| compatible | 4 → 4 | 72 → 72 | 40.5 → 40.5 |
| exactPair | 51 → 51 | 708 → 708 | 383.625 → 383.625 |
| moving | 41 → 41 | 548 → 560 | 282.5 → 283.25 |
| twoClusters | 84 → 62 | 1052 → 876 | 505.25 → 445.625 |
| storageOne | 19 → 19 | 336 → 344 | 202.125 → 202.25 |
| storageTwo | 18 → 16 | 324 → 308 | 182.25 → 182 |

The defaults model eight concurrent response slots, 20 ms latency, 16 KiB bodies and a 2,048 byte/ms FIFO shared link. Revalidation uses a common stock-primed cache and 256 byte responses. An entirely fresh primed cache incurs zero network delay on both sides. Regression tests also sweep latency-dominated links, independent per-response bandwidth, and up to 128 slots.

- **What drives the predicted Dify benefit?** The last demand completed at 444 modeled ms on both sides in the default cold case. The difference was waiting for unused requests. With 128 independent slots at 4 MiB/s each, both finished at 262.97 modeled ms.
- **What regresses?** If the parent changes its requirement, an older release may be needed. Across 726 such graphs and six networks, hard truncation reached 2.42× stock drain time in the worst case. Resumption reduced this to 1.077× or less in both cold and revalidation trials. It still lost in 1,316 of 4,356 cold trials.
- **What is omitted?** These are isolated solve traces with uniform payloads and no other traffic. They omit full project resolution, marker splitting, actual request scheduling and transfer sizes, cancellation, disk writes, and solver CPU. A real resolve may do enough useful work after the final demand to hide the entire drain.

The Dify reduction uses [the committed dependency graph](https://github.com/langgenius/dify/blob/8e8a3c54145f9d3d66388e53ba4c2d2602ddd10d/api/uv.lock), [these release declarations](../adaptive-base-retry/releases.json), and [release order](older-releases.json). It does not freeze registry HTTP responses. broadTos removes the priority conferred by an exact storage pin and includes 16 independent pinned packages. noExtras removes the proxies, twoClusters combines two independent reductions, and exactPair changes the parent's exact child pin with each attempt. The solver model includes gaps between releases, clause merging, backjumps and uv's repeated-conflict priority changes.

## Native reproduction

Run `bash build.sh NEW_DIRECTORY`. The script creates full checkouts, checks the PubGrub post-image blob, patches both crates, verifies the transitive Cargo graph of the uv binary, and records local diffs and binary hashes. It builds stock, local-link, API-only, lazy lookup, hard-cut and combined variants. It includes commands for the PubGrub tests and uv's local-index regressions.

The native script and Rust tests are supplied but unexecuted. VM allocation was unavailable. The personal GitHub integration could read charliermarsh/pubgrub but returned HTTP 403 for a tree write. The patch applies to `6449055dabbd4f0d6b8387c06746751dd47d1d8c`. Its resulting file has Git blob ID `764fa32c39ec84b0d9c273274bd49ebd0c3cd12b`. The patch was applied and compared with the source in memory.

Deferral can change which caller first registers a download. Test error equivalence for missing hashes, failed metadata, index proxy mapping errors, and servers whose range request support changes during the solve. The planner tests assume the selector and eligibility predicates return the same values when the batch resumes.

For a decisive native run, replay the Dify targeted upgrade, Dagster targeted and full upgrades, Langflow and the botocore and ordinary controls. Record when the final required metadata arrives and when uv exits. Compare all variants with paired cold and warm wall times. The model cannot qualify a revision under v1.

A separate attempt to reduce automatic backjumps [was withheld](../adaptive-base-retry/ORDERING.md) after tests found it could visit an additional base release.
