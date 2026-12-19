# Retrying a rejected base before its extra proxies

**Withheld after further tests.** See [the failure, minimized example and executable evidence](ORDERING.md).

The experiment is **ungraded**. No build VM was available. None of the numbers below measure uv wall time. The source edits are in [`c3a84099`](https://github.com/astral-sh/uv-dev/commit/c3a84099014691d24a716b39bef5eb940d55c465). The permanent-promotion comparison is [`2997961a`](https://github.com/astral-sh/uv-dev/commit/2997961ab80fabf4fc8ab96b5198a515384fd0af). Both use stock uv `3f339bd8176a51e7cc1d810b81a0dac46e79b722` as their baseline.

A proxy such as `unstructured[docx]` selects a version before uv inspects the dependencies of the underlying `unstructured` release. If these dependencies contradict an earlier decision, even an immediate rejection may require a backjump to undo the proxy pin. Give the base's next queue entry precedence over its proxies after a direct rejection. This preserves the priority among package names. Once PubGrub refreshes that entry again, discovery order applies unless another direct rejection renewed the tiebreaker.

## Model results

Each cell shows candidate attempts / automatic backjumps.

| Case | Discovery order | Permanent promotion | One-entry retry | Retry with domain clauses |
| --- | ---: | ---: | ---: | ---: |
| base | 582 / 24 | 208 / 2 | 208 / 2 | 90 / 2 |
| extra | 215 / 24 | 215 / 24 | 215 / 24 | 215 / 24 |
| mixed | 247 / 24 | 307 / 45 | 247 / 24 | 239 / 24 |
| compatible | 30 / 0 | 30 / 0 | 30 / 0 | 30 / 0 |
| unsatisfiable | 477 / 24 | 80 / 2 | 80 / 2 | 80 / 2 |

The model still loads all 25 distinct base releases on the conflicting base case. The savings come from avoiding repeated decisions after each jump. Giving the base permanent precedence regresses when the dependency that causes the conflict moves from the base to an extra.

Run `node model.mjs` with Node 20 or later. This prints the matrix and checks 23,328 outcomes against exhaustive version enumeration, including unsatisfiable inputs and feasible and infeasible preferences. The same JavaScript ran in V8. The model implements lazy dependency clauses, merging, proxy equality, priority refresh, unit propagation and learning. It holds priority among names fixed. The 16 independent packages represent earlier singleton pins. It omits uv's marker forks, source selection, manual reprioritization, prefetch and I/O.

The optional domain variant adds a valid clause before selecting a proxy. If part of the proxy domain lies outside the live base domain, requiring that part would require the base in the same part. The clause can propagate after a backjump too. These rows test the interaction in the model. The linked candidate changes only uv's retry order.

## Why Dify is a useful test

In the [committed Dify lock](https://github.com/langgenius/dify/blob/8e8a3c54145f9d3d66388e53ba4c2d2602ddd10d/api/uv.lock), graphon requests five unstructured extras. All 24 newer stable releases found through 2026-09-10 declared wrapt 2.x. The tos storage dependency pins wrapt 1.16.0. Dify later [overrode that pin](https://github.com/langgenius/dify/pull/42053). The override is absent from this input. See [the release declarations](releases.json) for exact sources. Eighteen came from PyPI release JSON and six from tagged project manifests. They are insufficient for replaying artifact responses.

The correspondence between 24 blocked releases and 24 backjumps in [uv #21902](https://github.com/astral-sh/uv/pull/21902) is a hypothesis to verify in a current trace. [uv #10833](https://github.com/astral-sh/uv/pull/10833) shows why promoting proxies above unrelated direct dependencies can yield stale solutions. The retry preserves their relative priority. Changing which virtual node of a name decides first can still affect selection, diagnostics and marker forks.

## Native diagnostic

Build stock and candidate in separate full checkouts with `cargo +1.100.0 build --locked --profile release -p uv --bin uv`. Run `python3.12 native.py /absolute/path/to/stock/uv /absolute/path/to/candidate/uv`. The script generates an offline wheel directory, restores the same seed lock and compares targeted upgrades. It retains the selector logs and checks the target version and byte equality of successful locks. The script has not run. It isolates the proposed mechanism. Qualifying the revision still requires real-project runs with controlled replay, paired cold and warm timings, a stock-versus-stock comparison and native correctness tests.
