# `uv cache clean <package>` leaves cached editable wheels

**Issue** astral-sh/uv#24251

**Classification** Cache cleanup bug

## Summary

On uv 0.14.0 with CPython 3.11.18 on Apple Silicon macOS (Darwin 27.0.0 arm64), the reporter created a local library named `demo` and installed it with `uv pip install --python testenv -e ./demo` using a fresh cache. `uv cache clean demo` printed `No cache entries found`, and the built wheel remained under `sdists-v11/editable/`. The reporter expected the same cache cleanup as for a non-editable local install and asked whether to open a PR.

## Classification

Named cache cleanup is documented to remove all cache entries for the named package. The retained editable wheel conflicts with that behavior. The report concerns the cached build artifact. [Cache documentation](https://docs.astral.sh/uv/concepts/cache/#clearing-the-cache)

In uv 0.14.0, `LocalSourceTree::cache_shard` selects separate URL-keyed cache directories for editable and non-editable local builds. In `CacheBucket::remove`, the local source distribution scan covers `path` and has no corresponding scan of `editable`. That traversal matches the observed difference between the two installs. [Local source cache selection](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution/src/source/local_source.rs#L44-L55) · [Wheel cache directory names](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/wheel.rs#L25-L45) · [Named cleanup](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/lib.rs#L1447-L1469)

## Reproduction

Reproduced on Linux x86_64 with the official uv 0.14.0 release and uv-managed CPython 3.11.18. The initial run with the installed uv 0.13.12 and CPython 3.12.3 also reproduced it, as did uv 0.14.0 with CPython 3.12.3. The macOS environment was supplied by the reporter. The fixture is a default `uv init --lib` project with the `uv_build` backend and no runtime dependencies. The runs used temporary projects, environments, Python installation directories, and caches with configuration discovery disabled.

Run with uv 0.14.0 on PATH:

```sh
scratch=$(mktemp -d)
cd "$scratch"
export UV_NO_CONFIG=1 UV_CACHE_DIR="$PWD/cache"
export UV_PYTHON_INSTALL_DIR="$PWD/python" UV_PYTHON_BIN_DIR="$PWD/python-bin"
uv python install 3.11.18
uv init --lib --no-workspace --python 3.11.18 demo
uv venv --python 3.11.18 testenv
uv pip install --python testenv -e ./demo
find cache -path '*/editable/*' -name 'demo-*.whl' -print
uv cache clean demo
find cache -path '*/editable/*' -name 'demo-*.whl' -print
```

The cleanup exited successfully and printed `No cache entries found`. Both searches found the same wheel under `cache/sdists-v11/editable/<source-key>/<revision>/demo-0.1.0-py3-none-any.whl`.

A control with the same project, uv 0.14.0, and CPython 3.11.18 used a fresh cache and environment:

```sh
export UV_CACHE_DIR="$PWD/noneditable-cache"
uv venv --python 3.11.18 plainenv
uv pip install --python plainenv ./demo
find noneditable-cache -path '*/path/*' -name 'demo-*.whl' -print
uv cache clean demo
find noneditable-cache -path '*/path/*' -name 'demo-*.whl' -print
```

The first search found the wheel under `sdists-v11/path/`. Cleanup reported `Removed 11 files (16.0KiB)` and removed the wheel.

A metadata-only case reproduced with uv 0.14.0 and CPython 3.12.16 on Linux x86_64. A local project declared dynamic dependencies and used an in-tree backend with a `prepare_metadata_for_build_editable` hook. `uv lock --offline` wrote `metadata.msgpack` under `sdists-v11/editable/` without building a wheel. `uv cache clean project` printed `No cache entries found` and left the metadata entry in place.

In `crates/uv/tests/build/cache_clean.rs`, `clean_package_pypi` and `clean_package_index` install index requirements and check that named cleanup removes the corresponding Simple API metadata. The parent regression in astral-sh/uv-dev#3811 adds `clean_package_editable`, which initially captured the retained wheel. [Cache cleanup integration tests](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv/tests/build/cache_clean.rs#L428)

## Fix

Package-specific source-distribution cleanup now scans both local cache roots, `path` and `editable`. It uses the cached package metadata to match URL-keyed entries, including entries created by metadata resolution alone. The existing archive cleanup handles any references removed with those entries.

The parent test, `cache_clean::clean_package_editable` in `crates/uv/tests/build/cache_clean.rs`, passed with its original assertion that the wheel was retained. It now verifies that named cleanup reports a removal and deletes the editable wheel. The existing `lock::lock_no_build_first_party_dynamic_metadata` test in `crates/uv/tests/lock/lock.rs` now uses named cleanup in place of a full cache reset, verifies that the editable metadata entry is removed, and checks that locking calls the metadata hook again. Both corrected expectations failed before the fix with `No cache entries found` and passed afterward.

Six focused debug-profile integration tests passed on Linux x86_64. They covered the editable wheel regression, PyPI and alternate-index cleanup, symlink handling, and dynamic metadata for the editable root project and a non-editable workspace member. An offline CLI round trip with CPython 3.11.18 removed both editable and non-editable wheels for `demo`, retained the unrelated editable wheel, and rebuilt `demo` on the next editable install. A separate round trip with CPython 3.12.16 removed metadata cached by the official uv 0.14.0 release and regenerated it with `uv lock --locked --offline`. Rust formatting and the diff whitespace check passed.

## Related

- astral-sh/uv#3869 (merged) introduced the separate `editable` cache directory for local editable builds. Its diff left the local package-removal scan under `path`.
- astral-sh/uv#6909 (closed) reported that named cleanup left package data behind in uv 0.4.1. The retained data was in dangling archives whose cache references had been removed.
- astral-sh/uv#6915 (merged) fixed astral-sh/uv#6909 by removing archives whose references disappear during named cleanup.
- astral-sh/uv#5352 (closed) tracked Simple API responses left behind for alternate indexes. The discussion in astral-sh/uv#5351 reported the same `No cache entries found` message for that case.
- astral-sh/uv#5353 (merged) fixed astral-sh/uv#5352 by aligning the alternate-index Simple API cache layout with the named cleanup scan.

## Search scope

The related-issue review covered open and closed issues, merged and unmerged pull requests, and tagged source. It cross-checked issue timelines and merged commits because PR keyword search missed a known merged match. The review found no earlier fix or open discussion covering named cleanup of local editable wheels. It also reviewed astral-sh/uv#10671 for cached tool environments, astral-sh/uv#11350 for rebuilds after source changes, and astral-sh/uv#20546 for reclaimed-space reporting.

Pull request: https://github.com/astral-sh/uv-dev/pull/3812
