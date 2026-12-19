# A PubGrub backtracking experiment

On a full ComfyUI LayerStyle dependency model, propagation inspected 174,352 clauses. Remembering the last package whose clauses were all inactive cut that to 10,325 visits and 1,992 extra ID probes. A separate change cut the comparisons needed to remove replaced dependencies from 185,663 to 15,737.

**Elapsed time is unknown.** No native builds, tests or paired cold/warm runs completed because there was no execution host. The patches passed exact context checks against the pinned PubGrub source. No PR or dependency update is proposed.

## What changes

`cache.patch` stores one package ID and an arena offset. On revisiting that package, probe backward at distances 1, 2, 4, … to find an old clause already known to be inactive. Skip it and all earlier clauses. New dependency batches can have internally out-of-order IDs, but they finish indexing before propagation, so no later append crosses that boundary. Clear both words on rollback.

`remove.patch` searches from the end for the unique superseded dependency and removes it while preserving list order. It moves the same suffix as retain.

`combined.patch` contains both. Each patch applies directly to [charliermarsh/pubgrub@6449055](https://github.com/charliermarsh/pubgrub/commit/6449055dabbd4f0d6b8387c06746751dd47d1d8c).

## Tradeoff

Across 35 orders of the full LayerStyle input, the median paired reduction in visits was 93.2%. Each before/after pair made identical choices, assignments and backjumps. It still tried 698 normalized pairs in manifest order. Expect no direct network saving.

On 22 projected Langflow and Dify locks with restored preferences, the cache saved 16 visits out of 31,732 and added 127 writes. Two alternately visited high-degree packages can evict each other continuously.

These counts come from an offline model. LayerStyle covers all 42 requirements, active extras and one CPython/Linux environment. It uses release-level metadata and makes two single-release substitutions. Langflow and Dify use unconditional requirements from historical locks. Neither is a universal uv resolve.

## Test with native uv

Use a normal uv development environment and full clones of the two target repositories.

```sh
python3.11 native.py /path/to/uv-dev /path/to/personal-pubgrub /tmp/propagation-builds
```

The unexecuted recipe builds five optimized uv binaries at [3f339bd](https://github.com/astral-sh/uv-dev/commit/3f339bd8176a51e7cc1d810b81a0dac46e79b722), including crates.io stock and a local unmodified baseline. It checks the resolved crate paths and build artifact IDs, runs correctness tests and records binary hashes.

Compare those binaries with the [paired replay runner](https://github.com/astral-sh/uv-dev/blob/d09c49cc0c70f26b007af29a971d265e05eb273d/scripts/resolver-replay/pairs/README.md). Separate diagnostics from timing. Fewer visits are insufficient evidence of an elapsed-time win.

For a work-count run, build the combined revision with additional counters.

```sh
study="$PWD"
python3.11 native.py --diagnostic /path/to/uv-dev /path/to/personal-pubgrub /tmp/pgdiag
cd /path/to/restored/project
/tmp/pgdiag/diagnostic/uv --no-progress lock --upgrade 2> /tmp/pgcost.log
python3.11 "$study/collect.py" < /tmp/pgcost.log
```

Use the same frozen fixture, resolver flags and cache setup as the timed runs. The example shows a full upgrade. The log distinguishes probes, visits, relation calls, prefix writes, merge comparisons and stable moves. Visits skipped in a scan interrupted by a conflict count as zero, since stock wouldn't have reached that prefix either. Keep this stderr-instrumented binary out of timing trials.
