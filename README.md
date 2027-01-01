# perf(uv-lock): avoid quadratic conflict check and per-edge ActivatedConflictItems re-encoding in to_resolution_from_packages (16x-30x faster)

Issue: astral-sh/uv#24258

Classification: enhancement

## Summary

The report proposes speeding up `InstallableExt::to_resolution_from_packages` for existing lockfiles that declare conflicts and activate many extras. It would reuse conflict-item encodings during discovery, replace the discovery pass’s linear extra-membership lookup with a set lookup, and scan each declared conflict set for its first two active extras.

The reporter measured 16.8×, 29.8×, and 20.4× median improvements on synthetic lockfiles with 100, 300, and 500 packages at commit `26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d`. The benchmark times materialization directly. Its parity evidence is matching node and edge counts at each size and matching diagnostic text in one conflict case. Full graph equality and end-to-end command timing remain unverified.

The closest work is astral-sh/uv#23565, an open rewrite of conflict discovery, and astral-sh/uv#21148, the merged encoding optimization for the final pass. Earlier work on package-index lookup and extra activation provides performance and correctness context. No existing item tracks the same performance request.

## Draft response

The conflict-discovery pass still rebuilds the activated items for each dependency it visits and checks every pair of activated extras against each declared conflict set in the worst case. The reuse in astral-sh/uv#21148 covers the final traversal, once activation is settled. The draft in astral-sh/uv#23565 replaces the earlier pass to fix package selection and spurious conflicts. Could you compare `uv sync --frozen --offline --dry-run` on a representative conflict-heavy lockfile across main, your patch, and that draft? The timings would help us decide whether to optimize the current pass separately.

## Classification

The checkout confirms avoidable work when materializing an existing lockfile with conflicts. The report requests lower runtime while keeping package selection and diagnostics the same. The earlier encoding optimization left this discovery pass in place, and the open draft that replaces it addresses correctness without establishing the performance outcome for this workload.

## Related

- astral-sh/uv#23565 · open pull request · Resolve transitive conflicts before selecting packages in `uv sync`. This draft replaces the same discovery pass with the shared export selection graph. Its diff removes the per-edge rebuild and the loop over pairs of all activated extras. It targets wrong package selection and spurious conflicts, and its test plan gives no timing for the reported workload.
- astral-sh/uv#21148 · merged pull request · Avoid re-encoding activated conflict items per dependency. This introduced `ActivatedConflictItems` and reused its encoding in the final traversal, where activation is fixed. The PR explicitly kept per-edge encoding in the earlier passes because they can still activate extras. The report targets that remaining work and the separate conflict-pair check.
- astral-sh/uv#21373 · merged pull request · Use integer indices when traversing locked dependencies. This benchmarked the same lock-to-resolution conversion and removed repeated package-ID hashing by caching integer indices. Its separate graph and frozen-sync timings show why the reported microbenchmark needs a command-level comparison.
- astral-sh/uv#18852 · merged pull request · Track newly-activated extras when determining conflicts. This fixed missing extras in astral-sh/uv#14645 by making each dependency's own requested extra visible to its marker check. That behavior constrains any change to how the discovery pass builds and reuses its activation state.

## Supporting evidence

- `crates/uv-lock/src/lock/installable.rs` gates the preliminary traversal on a nonempty conflict list. At line 626, it calls `UniversalMarker::evaluate` with the active projects, extras, and dependency groups plus the candidate edge’s newly requested extras. `newly_activated_extras` uses a slice membership check at line 47. In `crates/uv-resolver-types/src/universal_marker.rs`, `evaluate` constructs an `ActivatedConflictItems` at line 386 before evaluating the marker. The later traversal already reuses the encoding created at `installable.rs` line 694.
- At `installable.rs` line 677, the check enumerates pairs of all activated extras for each conflict set. `ConflictSet::contains` in `crates/uv-pypi-types/src/conflicts.rs` scans the set linearly. The set orders extra entries by package and extra name, matching the ordering of the activated-extra pairs. That supports the proposed ordering argument for the first reported pair as long as the selected extras and order of conflict sets stay the same.
- Any benchmark comparison should cover package and edge identities and the first conflict diagnostic when several pairs match. Existing conflict scenarios cover dependencies that activate an extra transitively and a parent that must be reachable before its dependencies can activate extras.
- The draft sync rewrite calls a shared validator that considers active items within each declared set and checks their marker overlap. That validator originated in astral-sh/uv#23564. The draft changes how selections are computed, so the removal of the old loops establishes code overlap while leaving the speed of the new path to measurement.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests in astral-sh/uv with gh. Literal searches covered `to_resolution_from_packages`, `ActivatedConflictItems`, `newly_activated_extras`, `tuple_combinations`, and `Found conflicting extras` / `enabled simultaneously`. Symptom searches covered slow frozen sync, large lockfiles with extras, and slow export. Mechanism and fix searches covered conflict discovery, marker encoding and reachability, pairwise checks, lockfile traversal, and the `performance` and `area:lock` labels. GitHub text search omitted known pull requests, so state-filtered listings and commit history for both the current and former source paths supplemented it. Inspected diffs, comments, and linked discussions. Ruled out astral-sh/uv#18317, astral-sh/uv#21954, and astral-sh/uv#24244 because they address lock creation, and astral-sh/uv#22615 because it compacts markers before serialization. Astral-sh/uv#22751 fixed repeated extra-activation propagation during export, and astral-sh/uv#22796 reports a false positive with the same diagnostic.
