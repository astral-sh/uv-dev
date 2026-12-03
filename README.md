# `python_find::python_find_search_path` test regression in 0.13.12 or 0.13.11

Issue: astral-sh/uv#23502

Classification: bug

Status: closed as fixed on December 3, 2026; astral-sh/uv#23523 merged into `main`.

## Summary

On Gentoo amd64 with uv 0.13.12, `python_find::python_find_search_path` reports a mismatch in its third snapshot: `uv python find` exits successfully but prints the Python 3.11 fixture path instead of Python 3.12. The follow-up clarifies that 0.13.12 was the first release to fail in that Gentoo setup, not 0.13.11: the `uv-0.13.12` Portage directory was the first to contain `3.12`. A standalone reproduction on Ubuntu x86_64 matches the reported output and shows that the same parent path also triggers the failure with earlier uv binaries. The report does not give the exact test invocation or Python patch versions. The initial “No interpreter found” output is expected for the empty-search-path snapshot.

## Classification

This was a path-dependent test fixture bug, not a demonstrated regression in interpreter discovery. The affected test used `.contains("3.12")` on each full fixture directory path. A parent named `uv-0.13.12` makes both entries match, so discovery receives Python 3.11 first and selects it as expected. Passing only the 3.12 directory selects Python 3.12. The filter was introduced with the test in astral-sh/uv#19034 and is identical in the 0.13.10, 0.13.11, and 0.13.12 tags. The managed-Python update in astral-sh/uv#23494 did not change the filter.

## Resolution

The merged fix selects the second fixture entry (Python 3.12) by position and passes only that directory to `UV_PYTHON_SEARCH_PATH`. The patch changes only the test, not interpreter discovery or its expected snapshot. The pull request reports that the exact integration test passed on Linux with both the default `TMPDIR` and a `TMPDIR` containing `uv-0.13.12`. For an unpatched checkout, the local workaround is to use a writable `TMPDIR` whose canonical path does not contain `3.12`.

## Reproduction

**Outcome: reproducible.** The targeted CLI fixture reproduced the third snapshot mismatch; the full Gentoo/Rust integration test was not run. The host was Ubuntu 24.04.5 LTS x86_64, and the fixtures used CPython 3.11.18 and 3.12.16. The installed uv on `PATH` was 0.13.9; published 0.13.10, 0.13.11, and 0.13.12 binaries were also tested. All fixture files, installs, and caches were isolated in a scratch directory.

From an empty working directory, provide two `python3` symlinks under version-specific directories and mirror the test's full-path substring filter. In this Bash example, set `py311` and `py312` to the absolute paths of the real CPython executables and `uv_bin` to `$(command -v uv)` or the absolute path to a release binary:

```bash
scratch=$(mktemp -d /tmp/uv-23502.XXXXXXXX)
temp_dir="$scratch/portage/dev-python/uv-0.13.12/temp"
fixture="$temp_dir/uv/tests/fixture"
older="$fixture/python/3.11"
newer="$fixture/python/3.12"
mkdir -p "$older" "$newer" "$fixture/work" "$scratch/home"
ln -s "$py311" "$older/python3"
ln -s "$py312" "$newer/python3"

search=''
for directory in "$older" "$newer"; do
    if [[ "$directory" == *3.12* ]]; then
        search="${search:+$search:}$directory"
    fi
done
cd "$fixture/work"
env -i HOME="$scratch/home" TMPDIR="$temp_dir" PATH="$newer:/usr/bin:/bin" \
    UV_PYTHON_INSTALL_DIR='' UV_PYTHON_DOWNLOADS=never UV_PYTHON_SEARCH_PATH="$search" \
    "$uv_bin" --no-config --cache-dir "$fixture/cache" python find
```

With the `uv-0.13.12` parent, all four uv versions received both paths in 3.11-then-3.12 order, exited 0, and printed `…/python/3.11/python3` instead of `…/python/3.12/python3`. With a `uv-0.13.11` parent, the same filter selected only 3.12 with uv 0.13.11 and 0.13.12; uv 0.13.10 also selected 3.12 under a `uv-0.13.10` parent. On uv 0.13.12 under the matching parent, explicitly passing only the 3.12 directory or putting it first returned 3.12. The unfiltered 3.11-first path returned 3.11, and an explicitly empty search path exited 2 with “No interpreter found,” even with 3.12 on `PATH`.

### Existing test coverage

- `crates/uv/tests/python/python_find.rs:1757`, `python_find_search_path`, asserts that the override hides `PATH` when empty, returns the first interpreter in the default fixture order, limits visibility to the intended 3.12 fixture, and respects reversed fixture order. In 0.13.12, the third assertion at `crates/uv/tests/python/python_find.rs:1781` fails when the filtering step accidentally retains the 3.11 directory. The test itself does not explicitly construct a parent path containing `3.12`.
- `crates/uv-test/src/lib.rs:940` roots the fixtures under the canonicalized OS temporary directory. On Unix the harness sets up normalized `python3` symlinks and joins their parent directories in fixture order (`crates/uv-test/src/lib.rs:1980`).

## Related

- astral-sh/uv#23523 (merged) — Fixes this report by selecting the Python 3.12 fixture by position instead of matching the full directory path.
- astral-sh/uv#19034 (merged) — Exposed `UV_PYTHON_SEARCH_PATH` and added `python_find_search_path` with the full-path substring filter. It introduced the test; it did not fix or track this failure.
- astral-sh/uv#19027 (closed) — The feature request that astral-sh/uv#19034 implemented. It establishes that the variable should replace `PATH` for interpreter discovery, but does not report a fixture filtering failure.
- astral-sh/uv#4376 (closed) — An earlier Gentoo discovery snapshot selected the wrong interpreter because fixture executables were not consistently named `python3`. The current test instead includes an extra, correctly named fixture.
- astral-sh/uv#4443 (merged) — Fixed astral-sh/uv#4376 by constructing the per-version Unix fixture directories with normalized `python3` names. Those directories are the inputs to the current test, but the fix did not address how this test selects one of them.

## Search scope

Searched open and closed issues for the exact test and snapshot identifiers, the missing-interpreter message, and the reported versions. Searched separately for Python discovery path overrides, wrong-version selection, and Gentoo/Portage snapshot failures, then for possible full-path substring and `TMPDIR` causes. Searched open, closed, and merged pull requests through PR search, recent PR listings, test-file history, cross-references, and the 0.13.10–0.13.12 tag comparisons.

Ruled out astral-sh/uv#17509 (missing `PATH` passthrough), astral-sh/uv#22383 (venv interpreter cache warming through symlinks), astral-sh/uv#16431 (offline managed-Python tests), and astral-sh/uv#9695 (version-constrained lookup of a version-named executable). The initial search found no pre-existing report of the same failure; astral-sh/uv#23523 fixed this report directly.
