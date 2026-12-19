# Should uv fetch old lock entries while backtracking?

**No uv speedup has been verified.** This experiment uses the topology of
committed locks to test whether index requests could overlap the time spent
waiting for metadata from rejected releases.

| Result | Status |
| --- | --- |
| Graph and schedule experiments | Executed in V8 |
| Exact baseline blobs and candidate changes | Verified |
| Full checkout, Rust build and regression tests | Blocked by build host availability |
| Native proxy smoke tests and real uv timing pairs | Pending |

## What changed

After PubGrub reports its first conflict, uv can request PyPI index pages
from the previous lock in spare download slots. Candidate selection, conflict
handling, and speculative wheel or build requests are unchanged. Each time
the solver asks for a name, the scheduler advances past that name in the old
breadth-first order. It skips old names that were passed over.

For example, if the old order was `A X Y B C` and the solver has asked for
`A` and `B`, the next hint is `C`. In the original experiment the queue
would fetch `X` and `Y` first, even after both were removed from the project.

The scheduler starts up to four background jobs, only when it sees fewer
than eight outstanding requests, some demand in progress and at least five
free download permits. It polls the regular queue first. The limits are
advisory because other tasks use the semaphore too.

Successes stay in a resolver-local inbox until that exact implicit index
request arrives. A failed fetch is retried on demand. When demand ends, uv
drops the unused futures. Real HTTP calls, CPU, memory and cache writes for
unused hints still count against the candidate.

This revisits [uv #7427](https://github.com/astral-sh/uv/pull/7427), which
queued the whole lock before solving. In these tests the queue can fill only
after a conflict and after regular work starts. Like the earlier experiment,
it can waste bandwidth. It can also disclose no-longer-required names.
The opt-in is for frozen public fixtures only. It bypasses custom indexes
and disables prefetch when recording resolution inputs.

## Reproduce the model

Use Node.js 22.16.0 and full clones at CLONE_ROOT/owner/repo.
[inputs.json](inputs.json) pins every commit, relative lock path and Git
blob ID. This experiment ran on verified source bytes read via GitHub's API.
The command below reads the same bytes with `git show` and verifies them.

```sh
node sensitivity.cjs
node reproduce.cjs "$CLONE_ROOT" > actual.csv
cmp results.csv actual.csv
```

The self-test compares 270,270 schedules against a direct recurrence. It also
checks a discarded strategy that used minimum cuts of the longest-path graph.
Exhaustive enumeration confirmed that the first cut takes the fewest pages
to save one round trip in the unlimited-capacity, equal-cost model. That
choice was unreliable under queuing and graph changes.

The playback merges versions and marker partitions by name, includes all
groups and extras, and treats non-PyPI metadata as available at startup.
It walks the graph in breadth-first order, with a single solver thread and
16 network slots. This is more optimistic than uv about detecting spare
capacity. Injected rejections at one of the nodes require eight batches
(1, 1, 1, 1, 1, 5, 10 and 4 metadata requests). Each decision costs 0.01
service units. Cold Simple pages cost 1–9 units, selected metadata costs
1–1.25, revalidation costs 1 and fresh cache hits cost zero. The study omits
implementation costs and assigns no cost to cache writes or verification.
Its scenarios vary queue order and service times, so their ranges are
sensitivity bounds, not confidence intervals.

## What generalized

[results.csv](results.csv) includes every project, prime, cache mode and
strategy. Changes are percentages of **modeled completion intervals**.
Negative means shorter. Medians and extremes are over 64 scenarios per row.

The training set used seven real commit topologies with 15% of names dropped.
The original idle queue often fetched dozens of skipped names. The cursor
reduced median excess cold requests on the Dagster graph from 32 to 6.5.

After freezing the cursor I used actual old and new locks to test drift.
Dify uses the commits before and after its wrapt override. Other rows compare
the March 2026 and current project pins in [uv #21902](https://github.com/astral-sh/uv/pull/21902).

| Cursor strategy | Cold | Warm full, initial prime | Warm full, upgraded prime |
| --- | ---: | ---: | ---: |
| Dagster | −5.27% | −3.35% | −0.58% |
| Dify | −2.50% | −4.00% | −0.14% |
| CrewAI | −0.86% | −0.25% | 0% |
| Docling | −0.32% | −0.03% | 0% |
| Open WebUI | −0.07% | 0% | 0% |

Warm targeted median changes were zero. The cursor's worst cold regression
was +1.51% (CrewAI). The eager strategy did better on cold Dify (−4.26%)
but cost +7.82% on warm full with an initial prime. Plain idle BFS beat the
cursor on warm Dagster. No strategy dominated.

The chronological tests excluded Langflow because it declares a non-PyPI
index. Feast, Haystack, sentence-transformers, Superset and ZenML lacked
a root uv.lock at one or both attempted commits.

## Test the Rust candidate

Use full checkouts at 3f339bd8176a51e7cc1d810b81a0dac46e79b722 and
540fbea8a78db24ea8437f806fd5beac86fb4213, respectively. In each checkout run

```sh
cargo +1.100.0 build --release --locked -p uv --bin uv
```

In the candidate checkout, the two scheduler tests cover admission, promotion
at shutdown, failed-hint retry and cancellation of unused requests.

```sh
cargo +1.100.0 test --locked -p uv-resolver --lib resolver::idle::tests
```

Use [the paired replay suite](https://github.com/astral-sh/uv-dev/tree/d09c49cc0c70f26b007af29a971d265e05eb273d/scripts/resolver-replay).
Its runner constructs a clean environment. From its scripts/resolver-replay
directory, apply `patch -p1 < /path/to/enable-in-runner.diff` to set
`UV_INTERNAL__PREFETCH_LOCKED_PYPI=1` for both arms. Capture the union of
requests made by both binaries, including unused hints.

Prioritize Dagster full and NumPy upgrades. Include a fresh lock or a
conflict-free project as a control. In a separate verbose run check for
"Prefetching previously locked PyPI index page" and compare logs, locks,
failures, requests and bytes. Count unique speculative starts, demand hits,
dropped requests and retries. Any real gain requires enough useful responses
to arrive before demand to pay for planning, inbox storage and extra transfers.
