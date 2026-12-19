# What the experiments test

## Separately buildable revisions

| Build | Commit | Contribution |
| --- | --- | --- |
| stock | [`3f339bd81`](https://github.com/astral-sh/uv-dev/commit/3f339bd8176a51e7cc1d810b81a0dac46e79b722) | Unmodified main |
| joint | [`8614cc6c6`](https://github.com/astral-sh/uv-dev/commit/8614cc6c60443405d1d78992c126157eb5bad49c) | One status table per package |
| inline | [`e3da4b995`](https://github.com/astral-sh/uv-dev/commit/e3da4b9956a2419e85dbf3317aa731e2c462b871) | First release inline |
| shared | [`be2613b12`](https://github.com/astral-sh/uv-dev/commit/be2613b1256577f67ddc460798cedb1e8bd098e5) | Copy larger histories on first write after a fork |
| checkpoint | [`cb442bb6c`](https://github.com/astral-sh/uv-dev/commit/cb442bb6cc2a2a42e8ba6f7c7f57daff9825a874) | Two insertion-ordered tables |
| bounded | [`faf0c99b9`](https://github.com/astral-sh/uv-dev/commit/faf0c99b947e6cb3990b19e8ebb1a0fc33c23ef6) | Limit restoration scans to inherited counts |
| local | [`867a8a417`](https://github.com/astral-sh/uv-dev/commit/867a8a4172d7c7c4d1a45dd21cc654a13e1dc760) | One empty selection cache per materialized fork |
| reuse | [`7380058ba`](https://github.com/astral-sh/uv-dev/commit/7380058ba072f875bd620309b4017c445790be04) | Reuse its allocation while sufficiently occupied |
| combined | [`7bde63506`](https://github.com/astral-sh/uv-dev/commit/7bde63506ff21ad4eb187bb3e63fed65d110d119) | Bounded checkpoint and reusable active cache |

The two local selection builds start from the same stock base as the joint-history series. All use uv’s stock PubGrub dependency.

## Correctness traps

- A Python constraint learned from a wheel sidecar still counts as a tried version. My first implementation missed that outcome. It is excluded from this table. The checked versions classify all four lowering outcomes in one exhaustive match. A loopback regression mixes malformed and Python-incompatible releases, then checks that uv fetches an otherwise unused sidecar in its first batch.
- A repeated version can count as tried without being safe for the decision-only fast path. Every replay checks these two replies separately.
- Read the previous count before inserting the current release. Revisiting a release can trigger a batch.
- The pending forks are visited depth-first. All earlier checkpoints are prefixes of the next one. Only a status change in that prefix must be logged.
- An append needs to be inspected on rewind only if it could have incremented a surviving package's count. Bound the scan by the last append that touched a protected package. Clamping this bound to the retained suffix endpoint remains conservative when more than one split is unwound.
- A matching package and range on a new branch still needs that branch's file pins. The combined model checks that each cache hit has them. Both selection-cache implementations clear the cache on every branch transition.
- Of 779,118 choices across 40,114 randomly nested branch materializations, rollback restored 51,251 statuses and decremented 125,402 counts. All replies matched cloned state. The stress case deliberately promotes preexisting releases while appending new ones to alternating packages.

## Inputs

**Enriched.** Twenty-two historical Langflow roots on one fixed interpreter, each with full, keep, and 23 targeted upgrade modes. Of 550 solves, 146 backjump. Runs also cover their composition with the fleet’s guarded decision retention model. [Data, solver and native comparison fixture](fixtures/README.md).

**Markers.** Ten historical roots, six Python 3.10.16 environments and six upgrade modes. The fleet's active-marker study supplies the records, solver and [Git blob pins](platform-fixture/langflow.cjs). I extended its corrected reference solver to report the actual searched range and allow completed-fork preferences. Reproduce the packed files from a Langflow checkout with `node verify-platforms.mjs PATH`. All release fields used by the solver were compared before and after packing, including clauses linking an extra proxy to its base. All 360 independent reference attempt and backjump counts reproduced.

## How much does the fork model matter?

In the late-split model, environments share every query through the first divergent candidate or dependency reply. When a sibling adds a preference, the already-executed prefix stays fixed. Subsequent choices try the matching partition's locked version first, then the highest eligible preference from a disjoint partition, then the usual highest-first choice. Full upgrade drops all lock preferences.

For v0.6.5 full upgrade, independent sibling solves take 5,655 choices across the shared tree. Updating preferences as siblings finish reduces that to 2,050 choices **even with stock history**. Neither setting changed final solutions. Counting the difference as an optimization would overstate the candidate's benefit.

A native uv run may split earlier, group markers differently, reject a wheel or prerelease differently, or visit environments in a different order. The experiments test both traversal directions and separately seeded partitions. No source, version, resolver-mode or partition order changes are proposed.

## Could a different order save more?

For two roots, I enumerated all 720 orders of the six initial partitions under each upgrade mode. Memoize by remaining partitions, accumulated preferences and the set of demanded releases. On v0.6.5 full upgrade the minimum and maximum choices were 2,786 and 2,790. Both need 305 distinct name/version pairs. Targeted upgrades never changed either count. With this little headroom and [known order-sensitive lock behavior](https://github.com/astral-sh/uv/issues/23838), I withdrew reordering from consideration.

## Reading the outputs

- `enriched.json` has column pairs [variant, counter], per-case rows [tag, upgrade, stock-search counters, retained-search counters] and fanout sensitivities. The journal variant records per-package edits. The delivered overflow variant needs no journal for ordinary appends.
- `markers.json` has named columns and rows [tag, upgrade, reverse, initial partitions, independent counts, inherited-preference counts, selection differences between preference policies]. Within either policy all candidate replies must match stock. Totals include sums and maxima. Capacity counts use a power-of-two growth model. They exclude destructor costs and allocation sizes.
- `orders.json` gives independently verified order witnesses for each minimum and maximum.

The original active-marker archive has SHA-256 `cfab7651ed3bd99a09abd8e96cdead133a7fabe029b064748919e209ef6f78bf`. Its digest was verified before extraction.

## Other directions tested

[Transitive prefetch deferral](https://github.com/astral-sh/uv-dev/tree/d0cbcdf4c6e4e69ee51c6df38c3ba86f82aa78f4/scripts/retained-prefetch/) saved 11 unused requests on a Dify reduction. It never activated in the 550 enriched Langflow cases and could suppress errors from skipped speculation. A proposed sibling-prefetch change lost its entire predicted benefit once the stock pre-visit iterator was modeled correctly. Both were withdrawn.
