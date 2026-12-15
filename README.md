# Absolute `tool.uv.sources` path of a path dependency is written relative in `uv.lock`, so the lock differs per checkout

astral-sh/uv#23694

## Summary

The app and its external local dependency `aaa` both declare the same absolute `tool.uv.sources` path to `bbb`. The lockfile keeps the app's requirement and the selected package source for `bbb` absolute. It records `aaa`'s requirement relative to the lockfile. Copying only the app and its lockfile to a different depth invalidates that requirement even though both libraries stay in place. The reporter expects `aaa`'s authored absolute path to stay absolute so both copies can use the same lockfile.

## Classification

Confirmed lockfile regression on the reported layout. uv 0.12.15 preserves the absolute path and accepts the relocated lockfile. uv 0.12.16 serializes that path as relative and rejects the relocated lockfile. The fixture declares the absolute path in `aaa`'s `pyproject.toml` and locks successfully with builds disabled, so the behavior applies to statically read source declarations.

## Related

- astral-sh/uv#20631 (merged) shipped in 0.12.16. It preserves the root project's authored source path when merging dependency metadata and makes dependency metadata paths relative by default.
- astral-sh/uv#20477 (closed) reports that Poetry-generated absolute paths overrode the root project's authored relative paths. astral-sh/uv#20631 fixed that case.
- astral-sh/uv#18176 (merged) shipped in 0.10.10. It preserves the form of explicitly absolute or relative paths in lockfiles and closed astral-sh/uv#16602.
- astral-sh/uv#16602 (closed) reports similar checkout-depth churn for directly configured shared local wheels.
- astral-sh/uv#18402 (merged) is the 0.12.0 changelog entry about preserving the form of paths passed to `uv add`. The present fixture declares its sources in `pyproject.toml` and runs `uv lock`.

## Reproduction

**Reproducible.** The installed uv 0.13.12 reproduced the issue on Linux x86_64 with CPython 3.12.3. The same fixture reproduced with the published Linux wheels for both reported uv versions, 0.13.10 and 0.13.14, and with 0.13.15. The report used macOS 26 arm64 and Python 3.13.15.

### Fixture and commands

Under an absolute temporary directory `$root`, create the three packages below. Give each package version `0.1.0`, `requires-python = ">=3.12"`, a build system with `requires = ["hatchling"]` and `build-backend = "hatchling.build"`, and an empty `src/<name>/__init__.py`. Write each source as a table entry such as `bbb = { path = "/absolute/temp/root/libs/bbb", editable = true }`, substituting the literal absolute path for your fixture.

| Directory | `project.dependencies` | `tool.uv.sources` |
| --- | --- | --- |
| `app` | `["aaa", "bbb"]` | `aaa` at `$root/libs/aaa`, `bbb` at `$root/libs/bbb`, both editable |
| `libs/aaa` | `["bbb"]` | `bbb` at `$root/libs/bbb`, editable |
| `libs/bbb` | `[]` | None |

```sh
lock() {
    uv lock --no-config --offline --no-build --no-python-downloads \
        --cache-dir "$root/cache" --python /usr/bin/python3 "$@"
}

cd "$root/app"
lock
lock --check
mkdir -p "$root/moved/deeper"
cp -r "$root/app" "$root/moved/deeper/app"
cd "$root/moved/deeper/app"
lock --check  # exits 1 on affected releases
lock
diff -u "$root/app/uv.lock" uv.lock
lock --check
```

### Observed results

On uv 0.13.12, the original lock passed `uv lock --check`. A copy in the sibling directory `$root/sibling-app` also passed. The deeper copy failed with exit code 1 and reported changed requirements for `aaa==0.1.0`. The diagnostic compared `$root/moved/deeper/libs/bbb` from the copied lock with `$root/libs/bbb` from the current requirement.

Re-locking the deeper copy changed one line in `aaa`'s `[package.metadata]`. The app's requirement and the selected source for `bbb` still pointed to the absolute path. The refreshed lock passed `uv lock --check` in the deeper copy.

```diff
-requires-dist = [{ name = "bbb", editable = "../libs/bbb" }]
+requires-dist = [{ name = "bbb", editable = "../../../libs/bbb" }]
```

- With `editable = false` in both declarations of `bbb`, the same check failed and re-locking changed only the `directory` path in `aaa`'s requirement.
- With `bbb` removed from the app's dependencies and sources, both `aaa`'s requirement and the selected `bbb` package source changed from `../libs/bbb` to `../../../libs/bbb`.
- On uv 0.13.14, `uv sync` and `uv run python -c 'import aaa, bbb'` each succeeded and rewrote the deeper copy's lock when started with the original lock bytes. The original app's `uv sync --locked` populated the temporary build cache for both commands. A second `uv run` in the deeper copy with the refreshed lock left the bytes unchanged.

| uv release | `aaa`'s `requires-dist` path for `bbb` | `uv lock --check` in the deeper copy |
| --- | --- | --- |
| 0.12.15 | Absolute | Pass. Re-locking produces identical bytes. |
| 0.12.16 | Relative | Exit 1. Lockfile needs updating. |
| 0.13.10, 0.13.12, 0.13.14, 0.13.15 | Relative | Exit 1. Requirements for `aaa` changed. |

### Implementation and test coverage

The observed version boundary coincides with the release of astral-sh/uv#20631. In this checkout, `path_source` can retain the authored path spelling (`crates/uv-distribution/src/metadata/lowering.rs:980`). Distribution metadata loading sets `force_relative` (`crates/uv-distribution/src/distribution_database.rs:802`). `PackageMetadata::from_distribution` clears it for the current project and workspace members and leaves it set for external dependencies (`crates/uv-lock/src/lock/mod.rs:8070`). `satisfies_requires_dist` compares the current and locked requirements after normalization (`crates/uv-lock/src/lock/mod.rs:4094`).

In `crates/uv/tests/lock/lock.rs`, `lock_relative_and_absolute_paths` checks that the root project's directly authored relative and absolute paths retain their form and that `--locked` succeeds in place. `lock_relative_transitive_poetry_paths` checks that Poetry-generated dependency metadata uses relative paths while the root's authored paths retain their form. Both exercise related path handling. The issue fixture adds an authored absolute source inside an external local dependency and checks the lock after relocating only the app.

## Search scope

The triage search covered open and closed issues and open, closed, and merged pull requests for `tool.uv.sources`, `uv.lock`, `requires-dist`, `uv lock --check`, and the changed-requirements diagnostic. It also covered worktree relocation, lockfile portability, transitive local sources, and the history of path spelling and metadata merging. astral-sh/uv#15417 concerns Git cache paths leaking into a lockfile. astral-sh/uv#19091 concerns path output from `uv pip compile`.
