# Combine the version histories

[Source diff](https://github.com/astral-sh/uv-dev/compare/3f339bd8176a51e7cc1d810b81a0dac46e79b722...be2613b1256577f67ddc460798cedb1e8bd098e5) · [native build and test script](build.sh) · [replay](model.mjs) · [all counters](results.json)

**Ungraded under v1.** No native build, correctness test or elapsed-time measurement was possible. The model predicts identical search and network work. Any speedup has to come from allocating, looking up and copying less solver state.

**Correctness fix.** The first version missed Python requirements learned from metadata. Mix one such release with four malformed releases. Stock starts its first batch on the sixth choice. The earlier code counted four failures and missed the batch. The checked revisions below record all four lowering outcomes through an exhaustive match. The mixed-metadata loopback test expects the unused sidecar to be requested.

## What gets removed?

When PubGrub revisits an already decided package version, stock uv still hashes and inserts that version into the prefetch history. The solver then checks a second history to learn that it already added the dependencies. Ordinary base packages store nearly identical sets in both histories, and each fork copies both sets.

The [joint-history commit](https://github.com/astral-sh/uv-dev/commit/8614cc6c60443405d1d78992c126157eb5bad49c) uses one entry per package ID and version. It preserves the distinction between two outcomes.

| Lowering result | Counts toward base-package prefetch | Can reuse the dependency clauses |
| --- | --- | --- |
| Unavailable, including a Python constraint read from metadata | Yes | No |
| Dependencies added | Yes | Yes |

uv checks whether a batch is due **before recording the current version**, including on a revisit. It still tracks URL and initial-version choices. A split that adds a version's dependency clauses records the version before copying state to children. Debug counts continue to include only unmarked base packages.

Name-based counts can use package IDs because the [package store interns by value](https://github.com/charliermarsh/pubgrub/blob/6449055dabbd4f0d6b8387c06746751dd47d1d8c/src/internal/arena.rs), and an unmarked base node is determined by its normalized name. Sibling forks may assign the same ID to different new packages. Each gets its own outer history and package store.

The [inline commit](https://github.com/astral-sh/uv-dev/commit/e3da4b9956a2419e85dbf3317aa731e2c462b871) handles first-choice success without allocating an inner hash table. The [sharing commit](https://github.com/astral-sh/uv-dev/commit/be2613b1256577f67ddc460798cedb1e8bd098e5) copies a larger history only when a child changes it.

## Counts from the hardest projected Langflow upgrade

| v0.6.5 full upgrade | Stock | Joint | Inline | With sharing |
| --- | ---: | ---: | ---: | ---: |
| Choices | 1,241 | 1,241 | 1,241 | 1,241 |
| Choices reusing dependency clauses | 831 | 831 | 831 | 831 |
| Batch starts | 23 | 23 | 23 | 23 |
| Nonempty inner tables created | 473 | 237 | 24 | 24 |
| Arc objects allocated | 0 | 0 | 0 | 24 |
| Version clones on insertion | 1,650 | 410 | 434 | 434 |

Keeping the existing preferences has no backjumps, takes 237 choices and never needs a second distinct version for any name. Its inner table count goes from 473 to zero. On the targeted grpcio-tools upgrade it goes from 473 to one.

Across all 550 inputs, 146 backjumped. The candidate created 540 inner tables and 540 Arc objects, against 322,048 tables in stock. All 131 batch boundaries, sizes and 24,111 decision reuses matched. Repeating with the fleet's guarded decision retention, the candidate created 542 tables. It matched all 129 batches and 15,513 decision reuses of that baseline.

**These are operation counts in the history code.** They exclude outer table allocations, hash table growth, allocation sizes and the rest of uv. They are measured on a [marker-free projection](fixtures/README.md), not a trace from a real uv invocation.

## What does sharing buy on a fork?

As a sensitivity test, branch halfway through the v0.6.5 full-upgrade trace and let 16 children finish the same suffix. Stock copies 7,785 Version keys. The joint table copies 3,900. With sharing this falls to 1,830 at the split, plus 300 on later writes. At a split before any registry decisions, sharing saves zero copies over the inline variant and allocates an extra Arc for every table that grows beyond one entry.

Arc adds indirection to multi-version lookups. Storing a status can increase bucket size. The cost matters especially for packages with many versions that are never forked, or non-base nodes for which stock already stored just one set. All variants still clone an outer table on fork. Keep the inline-only revision in the native comparison to isolate those costs.

## Reproduce

Run `node model.mjs`. The checked-in results were computed in V8. Differential replay checks every prefetch trigger and reuse decision. A separate test exercises unavailable metadata, same-name proxy packages, ID reuse in siblings, and URL and initial choices. The model reads the outcome dispatch from the Rust source and rejects unknown variants. Seed 746251923 produced 31,844 forks and 966,080 choices, all matching the stock representation.

Run `bash build.sh NEW_DIRECTORY` for full checkouts and matching Rust 1.100.0 release builds. It records the Cargo graph and tests each variant, including stock, against the new loopback regression. No Cargo manifest or PubGrub change is required. The [integration test](https://github.com/astral-sh/uv-dev/commit/be2613b1256577f67ddc460798cedb1e8bd098e5) checks a case where using the dependency replay set as the prefetch count would lose a request.

**Native commands and regressions are supplied but unexecuted.** VM allocation failed. Use the [projected wheel fixture](fixtures/README.md#compare-the-model-with-a-native-trace) to check model fidelity once native execution is available. For v1 the decisive test is paired cold and warm wall time on the original real projects with frozen network replay, alongside native work counts and correctness tests.

## Why withdraw the earlier scheduling change?

[Deferring speculative releases](https://github.com/astral-sh/uv-dev/tree/d0cbcdf4c6e4e69ee51c6df38c3ba86f82aa78f4/scripts/retained-prefetch/) never activated on the Langflow holdout. It avoided 11 unused requests on a reduced Dify graph. It can also skip operations with observable errors. For example, choose an omitted sidecar that fails every retry. Stock propagates the [transfer error](https://github.com/astral-sh/uv-dev/blob/3f339bd8176a51e7cc1d810b81a0dac46e79b722/crates/uv-resolver/src/resolver/provider.rs) even if the version is unused. A skipped selector call can also miss a lazy proxy-mapping failure. These are source-level findings, untested natively. The history change keeps both selection and request scheduling intact. Neither experiment supports a PR at this stage.
