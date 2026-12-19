# `package = false` is silently ignored for local wheels and source distributions

Issue astral-sh/uv#24125

## Summary

Before the fix, a local wheel or source distribution in `[tool.uv.sources]` accepted `package = false` without a diagnostic, and uv still installed the dependency. The report supplies a wheel source entry but gives no command, uv or Python version, or platform. It asks whether archive sources should support the override and proposes a warning for the current behavior.

## Classification

**Bug report.** The reported issue is the silent acceptance of an ineffective setting. A warning addresses the silent acceptance while preserving existing installs. Rejecting the setting or supporting virtual archive dependencies would change behavior for projects that already use it.

## Reproduction

**Reproducible** with the installed uv 0.13.12 (`x86_64-unknown-linux-gnu`) and CPython 3.12.3 on Ubuntu 24.04.5 LTS x86_64. The fixture used a standalone project with a single dependency and no dependency groups, an isolated temporary cache, and offline commands.

In a fresh temporary directory, create the package source and module.

```sh
repro_dir="$(mktemp -d "${TMPDIR:-/tmp}/uv-24125.XXXXXX")"
cd "$repro_dir"
export UV_CACHE_DIR="$repro_dir/cache"
repro_python="$(command -v python3)"
mkdir -p foo/src/foo wheel-false sdist-false
touch foo/src/foo/__init__.py
```

Use this for `foo/pyproject.toml`.

```toml
[project]
name = "foo"
version = "1.0.0"
requires-python = ">=3.12"

[build-system]
requires = ["uv_build>=0.13,<0.14"]
build-backend = "uv_build"
```

Build both archives with uv's bundled build backend.

```sh
uv --no-config --offline --no-python-downloads build --python "$repro_python" foo --out-dir artifacts
```

Use this for `wheel-false/pyproject.toml`. Use the same file in `sdist-false/pyproject.toml` with the path changed to `../artifacts/foo-1.0.0.tar.gz`.

```toml
[project]
name = "consumer"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = ["foo==1.0.0"]

[tool.uv.sources]
foo = { path = "../artifacts/foo-1.0.0-py3-none-any.whl", package = false }
```

Run these commands from the temporary directory for each consumer, setting `case_dir` to `wheel-false` or `sdist-false`.

```sh
uv --no-config --offline --no-python-downloads --directory "$case_dir" lock --python "$repro_python"
uv --no-config --offline --no-python-downloads --directory "$case_dir" sync --python "$repro_python"
"$case_dir/.venv/bin/python" -I -c 'from importlib.metadata import version; print(version("foo"))'
```

Both `uv lock` and `uv sync` succeeded without warning for each archive. The lockfile recorded `foo` with a `path` source, and the version check printed `1.0.0` after sync. In fresh consumers with `package = true`, `uv lock` exited with code 1 for each archive and reported “Source with `package = true` must refer to a local directory, not a file.” With `path = "../foo"` and `package = false`, uv recorded the directory dependency as virtual and left `foo` out of the synced environment.

The existing `sync_override_package` test in `crates/uv/tests/sync/sync.rs` uses a project directory and checks that sync installs it with `package = true` and removes it when the source override becomes `package = false`. The test uses a directory throughout. The archive cases above were verified with the installed executable.

## Implementation and documentation

`path_source` in `crates/uv-distribution/src/metadata/lowering.rs` uses the override to compute virtual status for directories and returns `PackagedFile` for `Some(true)` on local files. Before the fix, both `Some(false)` and `None` entered the same archive path branch without a diagnostic. Project and inline script metadata both use this lowering function.

`docs/concepts/projects/dependencies.md` defines path sources to include directories, wheels, and source distributions. Its examples for virtual dependencies use directories.

## Fix

Local archive path lowering now warns once per archive when it encounters `package = false` in project or inline script metadata. The warning explains that virtual dependencies require a local directory. The lockfile still records the archive as an installable path source, which frozen sync consumes as before.

The three parent regression tests in `crates/uv/tests/sync/sync.rs` from astral-sh/uv-dev#3725 passed on the original implementation and confirmed the silent install. After their lock snapshots were updated to require a warning, all three failed on the missing warning. The focused debug-profile checks below passed with the fix.

- `cargo test --locked --package uv --test sync sync_override_package` passed all three updated lock-to-frozen-sync cases and the existing directory override test.
- `cargo test --locked --package uv --test lock -- --exact lock::lock_wheel_path_relock_hash_mismatch lock::lock_sdist_path_locked_hash_mismatch` passed both local archive integrity tests, whose fixtures omit the override.

## Related

- astral-sh/uv#12014 (merged pull request). Introduced the per-source override in uv 0.6.5. The diff applies virtual status to directory sources and rejects `package = true` on archive paths.
- astral-sh/uv#11998 (closed issue). Prompted astral-sh/uv#12014. A maintainer confirmed that the vendored dependency was a local project directory whose own `[tool.uv] package = false` made it virtual. The reporter needed to force installation of that directory.
- astral-sh/uv#14413 (merged pull request). Closed astral-sh/uv#12015 in uv 0.8.0 by defaulting project directories to installable packages even without a build system. The diff changes the directory default and leaves the archive handling in place.
- astral-sh/uv#18346 (merged pull request). Clarified the default for path dependencies and explained virtual dependencies using directory examples. The change was documentation only.

## Search scope

Prior issue and pull request searches across states covered the source table, both `package` values, wheels, source distributions, the directory-only diagnostic, and proposed warning or validation changes. Release notes, pull request listings, file history, and linked discussions supplied the related items above. The search found no separate report of the silent archive behavior. astral-sh/uv#12352 concerns explicit `uv build`, and astral-sh/uv#22932 and astral-sh/uv#22937 concern dynamic versions of already-virtual workspace projects.

Pull request: https://github.com/astral-sh/uv-dev/pull/3726
