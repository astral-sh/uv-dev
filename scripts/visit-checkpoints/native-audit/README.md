# When does a real lock copy version history?

Run this diagnostic alongside the [paired Langflow replay](https://github.com/astral-sh/uv-dev/tree/d110549bbd052d221a22b4e16e45041e72aace7c/scripts/benchmark/langflow-replay). It answers two questions on the full workspace.

1. How much history has uv accumulated when it splits? A lock with many saved partitions can start each partition with empty tables. A newly discovered marker can copy thousands of entries into its siblings.
2. Does the checkpoint candidate preserve the stock decision sequence, including failed choices, backtrack destinations, cache hits and prefetch batch boundaries? The comparison exits on the first observable difference in a solve.

**Status.** The reader passed its synthetic tests in V8. All six applications of the unified patches were checked against the exact source files at the pinned revisions. The Rust, Cargo and shell steps require a native host and remain unexecuted. This diagnostic adds allocations, stderr I/O and synchronization. Use only the uninstrumented builds from [the parent directory](../build.sh) for elapsed-time results.

## Run on restored inputs

From this directory run the following outside timing.

```sh
node test.mjs
bash build.sh /absolute/path/to/new-directory
```

The script makes full checkouts and two instrumented release builds. Stock is at 3f339bd, the candidate at 7bde635 and the local PubGrub patch at 6449055 plus the supplied logging diff. The [PubGrub changes since 0.7.1](https://github.com/astral-sh/pubgrub/compare/5358eccd8ebd00149bc6c505d3fc6f253753ab25...6449055dabbd4f0d6b8387c06746751dd47d1d8c) touch documentation and CI. The version-ranges directory is [unchanged since 0.2.3](https://github.com/astral-sh/pubgrub/compare/c930bd7de799f2cef8671478ee0e273085983427...6449055dabbd4f0d6b8387c06746751dd47d1d8c). The build checks both source trees against the crates Cargo actually used for stock. It verifies the resolved path, version and features after applying the logging patch.

Use the same input, cutoff, interpreter, empty cache or warm cache seed, and frozen responses as the corresponding timed pair. With the [pair runner](https://github.com/astral-sh/uv-dev/tree/d110549bbd052d221a22b4e16e45041e72aace7c/scripts/benchmark/langflow-replay/pairs), keep the uninstrumented stock binary for priming. Use stock-audit in the candidate slot of one diagnostic run, then combined-audit in that slot of a second. Save their trial stderr and compare the proxy logs, warm freshness signatures and final locks with the uninstrumented trials. Exclude both diagnostic runs from timing statistics.

```sh
node report.mjs /path/to/stock-audit.stderr /path/to/combined-audit.stderr > work.json
```

The CLI writes per-solve counts even when the decision sequences differ. It exits nonzero on a difference, a failed or unfinished solve, or a malformed trace. Use a single filename to inspect an unsatisfiable solve. The error status can also indicate a transport error or panic. Classify the failure from the original log.

## Read the report

| Field | Definition |
| --- | --- |
| observedCopies | Stock measures the sizes at an actual Rc clone. In the candidate these three tables are absent from the fork object, so their sizes are zero by construction. Other data, such as prefetch scheduling state, may still be copied. |
| stockEquivalent | Independent reconstruction of the three stock tables from native choices, dependency outcomes and the actual fork tree. Stock's measurement must agree at every clone. |
| branches | The parent points to the split. Its localQueries counts choices through that split. env describes the child marker. Query counts on entry locate each point in the trace. |
| namedNodes | Includes groups, extras, markers and base packages. allNodes also includes the root and virtual Python and system nodes. |
| queries | Each request for a decision in the solve loop. The sum of searches, cache hits and fork continuations carrying an initial version. |
| searches | Calls to choose_version. Includes empty results and URL lookups. Internal iteration over a version list is outside this count. |
| registryPicks | Registry candidates returned by the demand selector, even if wheel compatibility or Requires-Python subsequently rejects them or triggers a fork. |
| attempts | Choices reaching on_progress, including all revisits and all uses of already-added clauses. The rejected count is separate and covers versioned Unavailable decisions returned before on_progress. |
| distinctCandidatePairs | Union of registry picks, attempts and versioned rejections, deduplicated by normalized package name and uv's own version equality. Versions inspected only by prefetch are outside this count. |
| batches | Batch prefetch triggers. Measure actual HTTP requests, cancellations and bytes separately in the simulator, including during priming. |
| directConflicts | Conflicts that uv records immediately upon adding dependencies. |
| propagationConflicts | Conflicts detected in PubGrub unit propagation, including a terminal conflict. A direct conflict can lead to a propagation conflict. Keep these counters separate. |
| automatic, manual | Calls reaching the PubGrub backtrack, effective calls that lowered the decision level, and the total levels removed. Failed manual lookups are excluded. |

The reader keeps sibling groups alive until their last child and then transfers ownership. It checks the exact stock conditions for dependency replay, selection reuse and each batch trigger, including whether a dependency was learned after Python metadata rejected a version. Range and version IDs are assigned by Rust hash maps using uv's equality. Solver package IDs can be reused independently in sibling branches.

Concurrent solves, including build dependencies, have separate rows. The comparator matches identical traces in any order, retaining duplicate solves. The behavior digest omits the variant name, process/thread IDs and copy counts. It includes version strings, query origins and range IDs. Agreement means identical recorded behavior. Check lock contents, marker coverage, exact sources and error diagnostics separately. Preserve the complete stderr and its digest. A digest of the surviving lines alone cannot detect arbitrary data loss.

## Reader tests

The fixture contains nested splits, a reused ID, a version rejected after receiving Python metadata, version aliases, an explicit index and a direct URL. Across its five branches, stock copies 11 tried keys, four dependency keys and three selections. The parser also checks three initially seeded roots, duplicate solves and reordered concurrent solves. Error termination and truncation are tested at each of 101 possible interruption points. Negative tests cover malformed records, unexpected clones, omissions of individual work events and changes in replay, prefetch or selection hits.
