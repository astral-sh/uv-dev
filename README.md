# `python_find::python_find_search_path` test regression in 0.13.12 or 0.13.11

Issue: astral-sh/uv#23502

Classification: bug

## Summary

On Gentoo amd64 with uv 0.13.12, the third snapshot of `python_find_search_path` returns the Python 3.11 fixture instead of Python 3.12. The test filters whole directory paths for `3.12`; the Portage parent directory `uv-0.13.12` makes both fixtures match. The pull request that introduced this test and an earlier Gentoo fixture fix provide context, but neither tracks this failure.

## Draft response

This is a bug in the test. It tries to build a Python 3.12-only search path by looking for `3.12` anywhere in each directory path. In your build, the parent directory `uv-0.13.12` makes the Python 3.11 fixture match too, and it comes first. The initial “No interpreter found” output is expected for the empty-search-path check.

The test should select the Python 3.12 fixture directly. Until then, you can try rerunning it with `TMPDIR` set to a writable directory whose full path does not contain `3.12`. The same filter is present in 0.13.11 and 0.13.10, so the failure on 0.13.12 does not by itself indicate a change in interpreter discovery.

## Classification

The fixture does not restrict interpreter discovery to the requested directory as the test intends. The source and reported path explain the mismatch without requiring a change in user-facing discovery. The faulty filter was introduced with the test in astral-sh/uv#19034 and is unchanged across 0.13.10, 0.13.11, and 0.13.12. This is a path-dependent test bug, not an established regression of an earlier fix or a duplicate of another report.

## Related

- astral-sh/uv#19034 (merged) — Exposed `UV_PYTHON_SEARCH_PATH` and added `python_find_search_path` with the full-path substring filter responsible for this failure. It introduced the test; it did not fix or track the failure.
- astral-sh/uv#19027 (closed) — The feature request that astral-sh/uv#19034 implemented. It establishes that the variable should replace `PATH` for interpreter discovery, but does not report a fixture filtering failure.
- astral-sh/uv#4376 (closed) — An earlier Gentoo discovery snapshot selected the wrong interpreter because fixture executables were not consistently named `python3`. The current test instead includes an extra, correctly named fixture.
- astral-sh/uv#4443 (merged) — Fixed astral-sh/uv#4376 by constructing the per-version Unix fixture directories with normalized `python3` names. Those directories are the inputs to the current test, but the fix did not address how this test selects one of them.

## Supporting evidence

- `crates/uv/tests/python/python_find.rs:1755` defines the empty-path, default-path, single-version, and reversed-order checks. The empty-path exit status 2 and the default-path result of Python 3.11 are expected. Only the single-version snapshot at `crates/uv/tests/python/python_find.rs:1781` is reported failing.
- `crates/uv-test/src/lib.rs:940` roots the fixtures under the OS temporary directory, and `crates/uv-test/src/lib.rs:1980` joins the Unix version directories in fixture order (3.11, then 3.12). Applying the test's literal predicate to the reported base path keeps both entries under `uv-0.13.12`; the `uv-0.13.11` parent does not itself match. The path predicate was verified against the reported paths; the full Gentoo test was not rerun.
- Tagged source confirms the same predicate in 0.13.10, 0.13.11, and 0.13.12. The latter two releases were both published December 1, 2026. For an upstream fix, select the 3.12 fixture by its identity rather than searching the rendered path; validate the targeted test with a temporary parent containing `3.12`.

## Search scope

Searched open and closed issues for the exact test and snapshot identifiers, the missing-interpreter message, and the reported versions. Searched separately for Python discovery path overrides, wrong-version selection, and Gentoo/Portage snapshot failures, then for possible full-path substring and `TMPDIR` causes. Searched open, closed, and merged pull requests through PR search, recent PR listings, test-file history, cross-references, and the 0.13.10–0.13.12 tag comparisons.

Ruled out astral-sh/uv#17509 (missing `PATH` passthrough), astral-sh/uv#22383 (venv interpreter cache warming through symlinks), astral-sh/uv#16431 (offline managed-Python tests), and astral-sh/uv#9695 (version-constrained lookup of a version-named executable). The 0.13.12 managed-Python update in astral-sh/uv#23494 did not change the failing filter. No existing item was found that tracks the same failure.
