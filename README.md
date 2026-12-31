# uv may implicitly use slow debug build if debug build is installed and release build is not

**Issue** astral-sh/uv#24253

**Classification** enhancement

## Summary

With uv 0.14.0 on Ubuntu 26.04, the reporter installs CPython 3.14.10 with `+debug` and leaves the regular build uninstalled. A bare `3.14.10` request in `uv run --no-project --python` uses the debug interpreter, as shown by `Py_DEBUG`, without a normal-output diagnostic. `uv venv --python` reports `Using CPython 3.14.10+debug`. The reporter wants uv to install the regular build or warn when it uses the slower interpreter implicitly.

The original debug-build PR introduced the fallback. The older Linux fix corrected download selection, and the managed prerelease warning provides a precedent for surfacing fallback.

## Draft response

A bare Python version request can use an installed debug build when uv finds no matching non-debug interpreter. That satisfies discovery, so `uv run --no-project` does not download a second build or warn. `uv venv` shows the selected variant as `+debug`.

To use the regular build, run `uv python install 3.14.10` explicitly, then retry in a fresh environment. uv prefers the regular build once it is installed. The open design choice is whether to warn on an implicit debug fallback or make bare version requests select only release builds.

## Classification

Source at uv 0.14.0 and the original integration test establish that a bare version request deliberately reuses an installed debug build when discovery finds no matching non-debug interpreter. The no-project run path emits selection details at debug log level, and venv accurately shows +debug. Requiring a release build or adding a warning would change the current behavior. The older Linux fix addressed download selection, so this report is a separate case.

## Related

- astral-sh/uv#11520 (merged) — Allow selection of debug build interpreters. Introduced the current policy in uv 0.8.18. Its discovery code saves an installed debug build as a fallback, and its integration test explicitly expects a bare request to find that build until a matching non-debug build is installed.
- astral-sh/uv#4774 (closed) — The python interpreter for linux installed by `uv toolchain` is debug built. Reported the same Py_DEBUG symptom on Linux when the old install command picked a debug artifact for a bare request. The new report starts with an explicitly installed debug build and exercises interpreter discovery.
- astral-sh/uv#4775 (merged) — Use optimized versions of managed Python on Linux. Fixed the download choice from astral-sh/uv#4774 in uv 0.2.22 and verified that an explicit install yielded Py_DEBUG=0. It predates the installed-debug fallback and did not change that policy.
- astral-sh/uv#16616 (closed) — Add a hint when a stable version of Python is available. Requested a warning when uv run uses a prerelease and a stable build is available. It is a precedent for surfacing interpreter fallback, with a trigger based on release stage.
- astral-sh/uv#16619 (merged) — Warn on managed prerelease interpreters when a stable build is available. Implemented the warning from astral-sh/uv#16616 in uv 0.9.9. The warning checks whether a managed interpreter is a prerelease. An installed final-version debug build does not meet that condition.

## Supporting evidence

- The Python versions guide describes debug builds as slower and documents their use when no other installation matches. [Debug Python variants](https://github.com/astral-sh/uv/blob/0.14.0/docs/concepts/python-versions.md#debug-python-variants)
- Discovery records the first eligible debug installation and returns it if the search finds no preferred match. A successful discovery returns from `find_or_download` before the interpreter download path. [Discovery in uv 0.14.0](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-python-discovery/src/discovery.rs#L1293-L1355) · [Find or download in uv 0.14.0](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-python-discovery/src/installation.rs#L177-L212)
- The no-project `run` path calls `find_or_download` and logs the interpreter at debug level. `venv` calls the same resolver and prints the interpreter with its variant suffix. [Run](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-project-commands/src/run.rs#L790-L855) · [Venv](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/src/commands/venv.rs#L158-L175) · [Interpreter reporting](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-python-discovery/src/reporter.rs#L65-L120)
- The `python_install_debug` integration test covers finding the sole installed debug build with a bare version, installing the regular build with the same bare version, and preferring that build on the next discovery. The release source and existing test establish the mechanism. The reporter's commands were not rerun. [Integration test](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/tests/python/python_install.rs#L1532-L1597)

## Search scope

Searched open and closed issues and open, closed, and merged PRs with authenticated gh. Literal queries covered Py_DEBUG, +debug, the venv selection output, and uv run, uv venv, and uv python install. Version-independent queries covered interpreter discovery, variant selection, optimized downloads, and warnings. PR keyword search returned no matches even for known fixes, so PR verification also used open and recent closed PR listings, changelogs, and linked diffs. Ruled out astral-sh/uv#4822 as another report of astral-sh/uv#4774, astral-sh/uv#15983 as download-list visibility, and astral-sh/uv#18862 and astral-sh/uv#20434 as different variant-selection cases. No existing item tracked changing or warning on this debug fallback.
