# Editable installs drop runtime dependencies the editable wheel adds (e.g. `editables`); regression in 0.2.5

Issue: astral-sh/uv#23629

Classification: bug

## Summary

With static `[project]` metadata and Hatchling's `dev-mode-exact = true`, the editable wheel declares `Requires-Dist: editables~=0.3`. Affected versions succeed at `uv pip install -e` without installing that requirement, and `uv sync` also omits it from `uv.lock`. The editable `.pth` hook cannot import `editables`, so `import peight` fails. The same omission was reproduced with pdm-backend's `editable-backend = "editables"`.

**Reported impact:** The reporter found the regression while experimenting with PEP 660 in `mde-pach/pep660-static` and says it does not block their own work. The confirmed failure is a Python runtime import failure, not just a type checker failing to find the package.

## Classification

This is a correctness bug: PEP 660 permits editable wheels to add runtime requirements needed by their editable mechanism, even when the project's ordinary dependencies are static. The `uv pip install -e` regression was independently confirmed between 0.2.4 and 0.2.5. The earlier issue search found no duplicate or fix specifically for missing editable-only runtime dependencies.

## Reproduction

**Reproducible.** Tested on Ubuntu 24.04.5 LTS, Linux x86_64, CPython 3.12.3, with the installed uv 0.13.12 and PyPI binaries for uv 0.2.4, 0.2.5, and 0.13.13. The report used Darwin 27.2.0 arm64 and CPython 3.12.11. All tests used fresh virtual environments, temporary files, and the public PyPI index.

The reporter's [integration fixtures](https://github.com/mde-pach/pep660-static/blob/main/tests/integration/cases.py) include `hatch-src@exact` (Hatchling 1.33.0) and `pdm-lib@editables` (pdm-backend 2.5.0). Both fixtures mark a Python module as unreachable under uv because `editables` is missing. These are expectations recorded in the external suite; the independently verified results are below.

Create `project/src/peight/__init__.py` as an empty file and use this `project/pyproject.toml`. No workspace, dependency groups, or lockfile are needed.

```toml
[build-system]
requires = ["hatchling==1.33.0"]
build-backend = "hatchling.build"

[project]
name = "peight"
version = "0.1.0"

[tool.hatch.build]
dev-mode-exact = true
```

Run from the temporary parent directory, using a fresh parent directory or virtual environment for each tested uv version:

```sh
uv venv --python python3.12 .venv
uv pip install --python .venv/bin/python --no-cache -v -e ./project
.venv/bin/python -c 'import peight'
```

- **uv 0.2.4:** Resolved and installed both `peight` and `editables==0.6`; the import succeeded.
- **uv 0.2.5, 0.13.12, and 0.13.13:** Logged `Found static pyproject.toml` and resolved and installed only `peight`. The installed `peight-0.1.0.dist-info/METADATA` contained `Requires-Dist: editables~=0.3`, but `uv pip list` did not list `editables`. The `.pth` hook raised `ModuleNotFoundError` for `editables`, and `import peight` then failed with exit status 1.
- **Project sync:** From a fresh copy of `project`, `uv sync --no-cache --python python3.12` with 0.13.12 and 0.13.13 installed only `peight`. The generated `uv.lock` did not contain `editables`, and `.venv/bin/python -c 'import peight'` failed the same way.
- **Controls:** `python -m pip install -e ./project` with pip 26.3 prepared editable metadata, installed `editables==0.6`, and the import succeeded. With uv 0.13.13, making only the project version dynamic (`dynamic = ["version"]`, read from `__version__ = "0.1.0"` in `src/peight/__init__.py` via `[tool.hatch.version]`) caused uv to log a call to `hatchling.build.prepare_metadata_for_build_editable()`, install both packages, and import `peight` successfully.

**Implementation evidence:** The 0.2.4 tag has a dedicated editable build-and-resolve path. The 0.2.5 tag can return static `pyproject.toml` metadata before selecting the editable build kind. The pre-fix resolver did the same through `StaticMetadata::read` in `crates/uv-distribution/src/source/mod.rs`. The static and dynamic version traces match those paths; the release boundary was tested, not individual commits.

**Existing tests reviewed:** `editable_dynamic` in `crates/uv/tests/pip_install/pip_install.rs` checks that a setuptools editable installs declared dynamic dependencies from a file. `lock_no_build_first_party_dynamic_metadata` in `crates/uv/tests/lock/lock.rs` checks that locking a dynamic root invokes its editable metadata hook. Neither covers static project metadata whose editable wheel adds a requirement.

**Verified workaround:** On uv 0.13.13, passing `"editables~=0.3"` alongside `-e ./project` installs the missing runtime dependency. For `uv sync`, adding the requirement to the default `dev` dependency group in this fixture adds `editables` to the lockfile and installs it. The import succeeds with either workaround.

## Fix

**Fixed for the reported backend modes.** Editable resolution and lockfile validation both used static requirements that could not include dependencies added by the editable backend. They now use the existing backend metadata path for Hatchling exact mode (including the wheel-target setting) and pdm-backend's `editables` mode. The static path still applies to ordinary wheel installs and editable modes that use plain paths, including Hatchling with explicit `dev-mode-dirs`.

Both parent regressions passed with the undesirable expectations, then failed after being updated to require `editables` and before production code changed. The same failure was observed with pdm-backend 2.4.6, whose editable wheel declares `Requires-Dist: editables`. Separately, `uv lock --check` accepted a stale lockfile after switching on Hatchling's wheel-target exact mode without changing `[project]`.

Focused debug-profile tests pass for both parent regressions (`install_editable_backend_runtime_dependency` and `sync_editable_backend_runtime_dependency`), the pdm-backend install, and the stale-lockfile check. The sync regression verifies `uv lock` records the dependency, `uv sync --frozen` installs it, and isolated Python imports the project. The lock regression verifies a stale lock is rejected and a regenerated lock is accepted. Existing static source-tree, no-build, and non-editable tests passed, as did manual controls for explicit `dev-mode-dirs` and regular wheel installation. Formatting and whitespace checks passed.

## Related

- astral-sh/uv-dev#3381 — Parent regression pull request with the editable install and frozen sync tests updated by this fix.
- astral-sh/uv#3869 — **Merged: Remove special-casing for editable requirements.** In the 0.2.5 tag comparison, this replaces the dedicated editable build-and-resolve path with the generic source-tree path, where valid static metadata can be returned before consulting the backend. This is historical context for the regression, not a fix for it.
- astral-sh/uv#3870 — **Merged: Add support for `prepare_metadata_for_build_editable` hook.** The May 28, 2024 release notes for 0.2.5 list this support. It applies when uv consults the backend and does not change the earlier static metadata return.
- astral-sh/uv#2695 — **Closed: Add metadata-only paths for editables.** Closed by astral-sh/uv#3869, it describes sharing the source-tree metadata shortcuts to avoid always building an editable wheel. It tracks the optimization, not the correctness of dependencies added only by an editable wheel.

## Search scope

Searched open and closed issues and open, closed-unmerged, and merged PRs on astral-sh/uv, including a paginated PR search when keyword results missed known PRs. Literal terms covered `editables`, `dev-mode-exact`, `editable-backend`, `_editable_impl_peight`, `ModuleNotFoundError`, `Requires-Dist`, and the editable hook. Conceptual searches covered missing dependencies after successful editable installs, lockfile omissions, and metadata differences without package, platform, or version constraints. Fix-oriented searches covered static metadata, PEP 660, and the 0.2.4-to-0.2.5 release changes. Candidate comments and linked fixes were reviewed.

Two close lookalikes are not duplicates: astral-sh/uv#21824 concerns malformed Hatchling metadata that hides already-declared requirements, rather than uv bypassing valid editable metadata; astral-sh/uv#2130 and its fix astral-sh/uv#2645 concern dynamic metadata from Hatchling for a non-editable wheel. The open Hatchling issue astral-sh/uv#12626 concerns a build-time path-rewrite error, not a successful install missing a runtime dependency.

Pull request: https://github.com/astral-sh/uv-dev/pull/3382
