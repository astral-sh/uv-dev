# Native reproduction status

**Blocked before checkout.** The executor had no ready VM. No native Rust build, test, elapsed time, traces or frozen HTTP capture are available for these commits. Git trees were created through GitHub and checked against the planned base, expected file sets and blob IDs. At the last check the main branches still matched both planning pins. Neither the model measurements nor the regression tests in the source qualify a change under Grader v1.

## Build the comparisons

From a full clone of astral-sh/uv-dev. This series changes no PubGrub dependency.

```sh
root=$(mktemp -d)
while read -r name rev
do
    git worktree add --detach "$root/$name" "$rev"
    (
        cd "$root/$name" &&
        test "$(git rev-parse HEAD)" = "$rev" &&
        cargo +1.100.0 build --locked --release --package uv --bin uv &&
        cargo +1.100.0 tree --locked --package uv-resolver > "$root/$name.tree"
    ) || exit 1
done <<'REVISIONS'
stock 3f339bd8176a51e7cc1d810b81a0dac46e79b722
defer 7bf0f5a404f2f9c5a2241f9d08ddb4850dba6e31
adjacent 92149e157a7ce44b93051ba8241d6a57806edcf3
pair adff984d827887c4ff7118d54747967346e0e09a
rangeAdjacent 4127ac7db7c592ad8d47cd5fda171d91f15f6c58
checked 8087ecf751b17d00dfaf181d5e15f4b5ee6cdc86
REVISIONS
```

Compare dependency trees and record binary hashes before testing. Cargo's default target path puts each binary in its worktree's target/release/uv. Ensure all worktrees use the same build flags and target settings.

Run formatting, uv-resolver unit tests and uv integration tests. The new tests cover the prefetch threshold after revisits and the effects of changing version ranges, local versions, markers and URL requirements. They do not yet exercise the async fetch path.

```sh
cargo +1.100.0 fmt --all --check
cargo +1.100.0 nextest run --locked --package uv-resolver --package uv
```

## Check whether uv actually takes the predicted path

Use the [native projection fixture at d0cbcdf](https://github.com/astral-sh/uv-dev/tree/d0cbcdf4c6e4e69ee51c6df38c3ba86f82aa78f4/scripts/retained-prefetch/langflow#compare-the-model-with-a-native-trace). Its materializer has every projected wheel. Its runner detects the first difference between the stock binary's selection trace and the modeled upgrade.

In additional diagnostic runs, compare the first batch's contents, ordinary and predicted metadata reads, which predictions are consumed, the final locks and any unused work at shutdown. Include broken sidecars and cancellation when a private read already has a registered consumer. Revisit the wheel, source, marker-fork and preference cases in the uv integration suite.

## Grade on real workspaces

Use the [complete-workspace replay at d110549](https://github.com/astral-sh/uv-dev/tree/d110549bbd052d221a22b4e16e45041e72aace7c/scripts/benchmark/langflow-replay) for Langflow. That recipe pins a different input, an 845-entry uv.lock with 19 resolution markers, CPython 3.14.0 and the PyTorch sources. For each operation, the [paired runner](https://github.com/astral-sh/uv-dev/tree/d110549bbd052d221a22b4e16e45041e72aace7c/scripts/benchmark/langflow-replay/pairs) restores the same project and cache state and records elapsed times separately from diagnostics.

Start with stock against stock and find the operations that still backtrack. Capture the union of requests outside timing and freeze before comparison. Use the same snapshot and simulator settings for stock, defer, adjacent, pair and checked. In particular, comparing checked only with stock cannot tell whether the range bookkeeping pays for itself over pair. Include restored real Dagster and Dify locks and ordinary controls before deciding on a PR.
