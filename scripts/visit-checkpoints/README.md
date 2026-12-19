# Constant-size checkpoints for uv’s version history

**No verified elapsed-time win.** The [uv-only experiment](https://github.com/astral-sh/uv-dev/compare/3f339bd8176a51e7cc1d810b81a0dac46e79b722...7bde63506ff21ad4eb187bb3e63fed65d110d119) reduces work needed to *remember* a search. Its model tests reproduce stock’s candidate choices, replay decisions and prefetch schedule. The native build, correctness suite and cold/warm timings are unexecuted. Grader v1 status is ungraded. No PR.

The [native diagnostic](native-audit/) records real split points and measures the histories stock actually clones. It compares decision traces and checks every copy count against a reconstruction. Its reader has synthetic tests. The instrumented Rust build remains unexecuted.

## What can a child fork actually reuse?

Stock clones three histories. It immediately clears one. The other two hold many of the same version keys.

| State | What a child needs | Change |
| --- | --- | --- |
| Last selected version for a range | Empty cache, since the environment changed | Keep one active cache outside the fork stack |
| Versions tried, for prefetch | All distinct versions tried in the prefix | Store one visit per package ID and version |
| Versions whose dependencies were added | Only these visits may reuse dependency clauses | Keep this status on each visit |

The solver keeps the first version for each package in an insertion-ordered table. All later versions go in a second table. Some specially constrained upgrades or Python splits can turn a tried version into one whose dependencies have been added.

**At a split**, save the lengths of both tables and the log of such promotions. A suspended checkpoint holds three integers regardless of the search depth.

**Before visiting a sibling**, restore changes to inherited statuses, truncate both tables and restore counts for any surviving packages. A new package introduced on one branch can reuse a discarded sibling's numeric ID without inheriting its choices. With no pending sibling there are no status changes to log.

## Work counts from executed models

| Enriched Langflow v0.6.5 full upgrade | Stock | Combined |
| --- | ---: | ---: |
| Choices | 1,241 | 1,241 |
| Decisions reusing prior clauses | 831 | 831 |
| First and later prefetch batches | 23 | 23 |
| Permanent-bound lookups for prefetch | 1,240 | 23 |
| Version clones on insertion into the histories | 1,650 | 410 |
| Per-package history tables | 473 | 0 |

The last row excludes the two solver-owned tables, their growth and every other uv allocation. No bytes or CPU time are inferred from these counts.

**Late splits.** Ten historical Langflow roots × six upgrade modes, active extras and markers on six platform environments. Share the query prefix until the first different answer. Apply completed siblings’ version preferences to each unsolved suffix. Stock copied 36,797 history keys and 18,990 cached selections. The combined design copied zero. On rewind it discarded 29,353 first visits and 188 later visits. Five surviving counts needed restoration.

**Initial splits.** Start the same environments as separate partitions. Stock also copies zero history and selection keys. The distinction matters in real projects. At the pinned revision [a full upgrade discards the stored forks](https://github.com/astral-sh/uv-dev/blob/3f339bd8176a51e7cc1d810b81a0dac46e79b722/crates/uv-lock-operations/src/validated_lock.rs). A targeted upgrade can reuse them. Later splits can still occur.

**Costs moved elsewhere.** The two insertion-ordered tables have index and capacity costs. On the 1,241-choice example the second table had 406 lookups or insertions. Adversarial interleaved forks can require a log entry for every inherited status promotion. Reusing the selection buffer can clear more slots than stock. In the late-split model the estimated number cleared rose from 73,728 to 79,360, while the number of entries rehashed during growth fell from 48,576 to 33,984.

## Reproduce

```sh
node run.mjs enriched > enriched.json
node run.mjs markers  > markers.json
node run.mjs orders   > orders.json
bash build.sh /tmp/uv-checkpoints
```

[Per-case outputs](results) · [methods, controls and limits](METHODS.md) · [build and test script](build.sh)

The JavaScript studies ran in V8 with in-memory files and module bindings. Both fixture generators read pinned Git blobs and can independently rebuild their input bytes. The Bash script supplies full checkouts, Rust 1.100.0 release builds, Cargo graph checks and stock/candidate tests. **It has not been run.** VM allocation was unavailable.

For a native diagnostic, [materialize the projected wheel index and compare the first differing selection](fixtures/README.md#compare-the-model-with-a-native-trace). For a v1 test, the fleet's [complete Langflow workspace replay recipe](https://github.com/astral-sh/uv-dev/tree/d110549bbd052d221a22b4e16e45041e72aace7c/scripts/benchmark/langflow-replay) accepts these binaries. Screen the real stock cases there first. A native fork trace, matched cold/warm comparisons, uncertainty estimates and correctness checks are needed before recommending any variant.
