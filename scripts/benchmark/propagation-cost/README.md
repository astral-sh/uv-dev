# Avoid rechecking settled dependency clauses

**Elapsed time is unknown.** No host was available for a full checkout, Rust build or controlled cold/warm comparison. These are offline model results. The patches are ungraded. This branch changes no uv runtime code.

On the full LayerStyle model in uv lock order, stock tried 706 package/version pairs and inspected 178,304 clauses. With `settled.patch` it tried the same pairs, made the same backjumps and inspected **9,609 clauses**.

## Where work disappears

| Model workload | Propagation visits | Package scans¹ | Queue comparisons |
|---|---:|---:|---:|
| LayerStyle, stock search | 178,304 → 9,609 | 2,686 → 2,080 | 10,700 → 9,182 |
| LayerStyle, combined search heuristics | 8,442 → 5,458 | 1,633 → 1,426 | 6,587 → 5,077 |
| Langflow full upgrades, 30 projections | 157,884 → 112,868 | 41,269 → 33,075 | 119,812 → 23,690 |
| Langflow keep controls, same inputs | 52,883 → 22,541 | 20,128 → 9,616 | 99,412 → 243 |

¹ Includes scans that return before looking up the package's clause list.

The first row still makes 1,249 attempts, 11 automatic backjumps and 3 manual backtracks across 233 normalized packages. [Lock order](https://github.com/astral-sh/uv-dev/blob/3f339bd8176a51e7cc1d810b81a0dac46e79b722/crates/uv-resolver/src/resolver/mod.rs#L3834-L3869) sorts ordinary requirements by distribution name. The second row uses a peer's search changes as its own baseline. Those changes avoid much of the AWS release tail, leaving less propagation to optimize.

A separate stable deletion edit reduces LayerStyle merge comparisons from 183,574 to 12,916. It still moves the same 10,352 IDs. Neither edit directly saves metadata requests.

[LayerStyle counts](results/layer.csv) · [Langflow counts](results/langflow.csv) · [Randomized tests](results/oracle.json)

## Why one bit per package is enough

A set bit says every clause in that package's list is contradicted. There can be one exception shared across the solver, the dependency batch just added.

Suppose A was settled and its next candidate adds five dependencies. At most the last five entries of A's list can need scanning. Merging deletes old entries and appends their replacements, so this works even when arena IDs are out of order.

When A was just decided, each of its new dependencies will be settled or will trigger a conflict. In the former case a previously settled child won't need propagating. In the latter, PubGrub discards its work queue. Either way we can avoid trying to enqueue that child. This matters on wide manifests where each derivation normally searches the queue for duplicates.

The rejection shortcut uses a peer's proof. If an ordinary new dependency excludes A's whole candidate range, it also settles every sibling. Old parts of merged clauses were already settled. A self-dependency might exclude only *part* of the range, so it cannot discharge siblings.

If a pending clause stays inconclusive, dirty its endpoints. Standalone additions such as proxies also dirty their endpoints. A scan of another package while a batch is pending uses its full list. Overlapping batches, rollback or restoring an earlier partial solution clear the bitset.

## Costs and counterexamples

On LayerStyle, the optimization adds 2,395 bit tests, 1,196 word writes and 51 word initializations. At peak, six 64-bit words are in use with the fixture’s preassigned package IDs. Actual allocator, cloning, sync checks and wall time remain unmeasured.

* Disabling sibling discharge takes LayerStyle from 9,609 to 18,520 visits. Disabling queue omission preserves the visit savings but restores all 2,686 package scans.
* A peer's per-package stamped prefix takes 10,015 visits on the same stock search. It beats this patch on visits in three of the twenty LayerStyle configurations, all using the “live” search heuristic. It preserves certificates across some backjumps. This patch clears all bits at each jump.
* In 11 of 240,000 randomized comparisons, the patch made up to two more relation calls. A skipped sibling is inactive but may lack an explicit contradiction stamp. Another row might check it again.
* `cache.patch` is my smaller, eight-byte alternative. It gallops backward through one package's previously certified prefix. It takes 13,487 visits on LayerStyle, saves little work on keep controls and misses entirely when two high-degree packages alternate. See the [initial lab](https://github.com/astral-sh/uv-dev/tree/47c5bd045308faf32a6923106bdc2ce9d9c2317a/scripts/benchmark/propagation-cost).

A large visit reduction can yield little elapsed benefit if most removed visits were cheap stamp checks or hidden by network waits.

## Correctness checks completed in V8

Exact logged assignments, causes, attempts, conflicts, priority charges, backjumps and outcomes match in each comparison. LayerStyle solutions are also checked against original requirements. The test matrix includes both LayerStyle interval models, five search policies, both requirement orders, 360 marker-aware Langflow cases and 2,640 further paired solves with Dify/Langflow projections and ten search strategies.

Four randomized suites of 60,000 cases each use an exhaustive satisfiability oracle. They include missing releases, widened ranges, empty requirements, self-dependencies and interleaved ordinary and proxy-style publications. The interleaving suites reuse the missing-release registries with different operation schedules. Model assertions check the actual contradiction of omitted clauses and queue entries.

LayerStyle uses all 42 manifest requirements and active extras in one CPython/Linux environment. Its release-level data assumes empty dependencies when wheel metadata is missing and makes two single-release substitutions. Langflow uses ten historical lock inputs and three platform configurations. It can miss extra metadata outside the restored locks. The sorted cases include a fixed project decision. These are restricted registries, without universal fork execution, builds or network activity.

## Reproduce through native uv

Run from this directory in a uv development environment with Rust 1.100.0, the repository's test prerequisites and full clones of both target repositories.

```sh
python3.11 native.py /path/to/uv-dev /path/to/personal-pubgrub /tmp/pg-builds \
  --only stock local-base remove settled settled-remove
```

The unexecuted recipe uses detached worktrees pinned to [uv-dev@3f339bd](https://github.com/astral-sh/uv-dev/commit/3f339bd8176a51e7cc1d810b81a0dac46e79b722) and [personal PubGrub fork@6449055](https://github.com/charliermarsh/pubgrub/commit/6449055dabbd4f0d6b8387c06746751dd47d1d8c). It checks both crates' versions, manifest paths and build artifact IDs. It records dependency differences, test output, source and binary hashes.

Each variant starts at the same commits. `settled-remove` applies `remove-after-settled.patch` on top of `settled.patch`. For the earlier one-slot experiment use `cache` and `combined`.

Use the [paired network replay runner](https://github.com/astral-sh/uv-dev/blob/d09c49cc0c70f26b007af29a971d265e05eb273d/scripts/resolver-replay/pairs/README.md) with the matched release binaries. Compare with both crates.io stock and the local unmodified baseline.

For separate work-count runs, build the instrumented pair.

```sh
python3.11 native.py --diagnostic /path/to/uv-dev /path/to/personal-pubgrub /tmp/pg-diag \
  --only counts-base counts-settled
```

Run both with `--no-progress` and the same frozen inputs used for timing. Sum the counts from each stderr log with `python3.11 collect.py < run.log`. Diagnostics share counters across forks and print on final drop. Queue counters cover derivation scheduling. Relations count propagation only in native diagnostics and also include admission checks in the model. Keep these binaries out of timing runs. Snapshot tests run on the production variants, where stderr is unchanged.
