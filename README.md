# `uv cache clean <package>` does not remove editable installs

**Issue** astral-sh/uv#24251

**Classification** bug

## Summary

On uv 0.14.0 with Python 3.11.18 on Apple Silicon macOS, the reporter installed a local `demo` project using `uv pip install --python testenv -e ./demo` with a fresh `UV_CACHE_DIR`. Running `uv cache clean demo` printed `No cache entries found`, and `demo-0.1.0-py3-none-any.whl` was still present under `sdists-v11/editable/`. The reporter expects the same by-name cleanup as for a non-editable local build and asks whether to open a PR.

astral-sh/uv#3869 introduced the separate editable cache directory that named cleanup skips. The closest earlier cleanup bugs, astral-sh/uv#6909 and astral-sh/uv#5352, involved dangling archives and alternate-index metadata, respectively.

## Draft response

You’re right that `uv cache clean demo` should remove the cached wheel from your editable build. uv stores it under `editable`, and package-specific cleanup only checks `path` for local builds. That’s why it can report “No cache entries found” while the wheel is still there.

Yes, a focused PR is welcome. Please include a regression test that installs a local project with `-e` and verifies that `uv cache clean <package>` removes its cached wheel. Please describe the change in your own words and follow our [AI contribution policy](https://github.com/astral-sh/.github/blob/main/AI_POLICY.md).

## Classification

The documented behavior of `uv cache clean <package>` is to remove all cache entries for that package. In both uv 0.13.17 and 0.14.0, local editable builds go under `editable` and by-name cleanup only scans `path` for local builds. That omission explains the retained wheel and misleading `No cache entries found` output. The historical fixes address separate cache entries. No earlier fix or open discussion covering this omission was found.

## Related

- astral-sh/uv#3869 (merged) — Remove special-casing for editable requirements. Introduced a separate `editable` cache directory for local editable builds. The diff added that destination and left the package-removal scan of local builds under `path`.
- astral-sh/uv#6909 (closed) — Two-step cache clean and prune needed to remove package from cache. The same named cleanup command left package data behind in uv 0.4.1. Maintainer discussion and the linked fix identify dangling archives after cache references were removed. Here the editable wheel and its cache entry are skipped during package matching.
- astral-sh/uv#6915 (merged) — Remove dangling archives in `uv cache clean ${package}`. Fixed astral-sh/uv#6909 by removing archives whose references disappear during named cleanup. The editable build directory is a source-distribution entry outside that archive cleanup.
- astral-sh/uv#5352 (closed) — `uv cache clean pkg` misses simple API responses for alternate indexes. Tracks a different cache layout omission with the same named cleanup command and the same reported message in astral-sh/uv#5351. The retained entries were Simple API metadata for a non-PyPI index.
- astral-sh/uv#5353 (merged) — Remove Simple API cache files for alternative indexes in `cache clean`. Fixed astral-sh/uv#5352 by aligning the alternate-index Simple API cache layout with what cleanup scans. Local editable wheel builds use a separate source-distribution cache.

## Supporting evidence

- `LocalSourceTree::cache_shard` selects `WheelCache::Editable` for editable local directories and `WheelCache::Path` for non-editable ones. `WheelCache::root` maps these to separate URL-keyed directories. [Local source cache selection](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution/src/source/local_source.rs#L44-L55) · [Wheel cache directory names](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/wheel.rs#L25-L45)
- `CacheBucket::remove` uses cached metadata to find matching names for local builds under `path`, then moves on to Git entries. The same omission is present in both release tags and in the checkout. The CLI uses `No cache entries found` as the empty removal summary. [0.13.17 cleanup](https://github.com/astral-sh/uv/blob/0.13.17/crates/uv-cache/src/lib.rs#L1391-L1414) · [0.14.0 cleanup](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/lib.rs#L1447-L1469) · [Checkout command](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv/src/commands/cache_clean.rs#L72-L89)
- The cache docs promise removal of all entries for a named package. The checkout has named cleanup tests for PyPI and alternate indexes, with no editable clean case in that test module. The terminal output and remaining wheel path are from the reporter’s reproduction. The cache traversal was verified in source. [Cache documentation](https://docs.astral.sh/uv/concepts/cache/#clearing-the-cache) · [Cache cleanup integration tests](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv/tests/build/cache_clean.rs#L428)

## Search scope

Searched open and closed astral-sh/uv issues and open, closed, and merged pull requests with authenticated gh. Literal searches used `cache clean`, `uv pip install -e`, `No cache entries found`, `sdists-v11`, and `0.14.0`. Conceptual searches covered named cache removal, retained local or editable wheels, and cache invalidation without the demo name, Python version, or platform. Followed issue comments and timelines to their fixes and checked recent PR lists, merged commits, and tagged source. PR keyword search missed a known merged match, so the PR findings also rely on those listings and links. Ruled out astral-sh/uv#10671, which concerns a cached tool environment, astral-sh/uv#11350, which concerns rebuilds after source changes, and astral-sh/uv#20546, which concerns reclaimed-space reporting.
