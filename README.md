# Editable installs drop runtime dependencies the editable wheel adds (e.g. `editables`); regression in 0.2.5

Issue: astral-sh/uv#23629

Classification: bug

## Summary

With static `[project]` metadata and Hatchling's `dev-mode-exact = true`, the reported editable wheel declares `Requires-Dist: editables~=0.3`. `uv pip install -e` succeeds without installing that requirement, and `uv sync` omits it from `uv.lock`. The editable import hook then cannot load, so `import peight` fails with `ModuleNotFoundError: No module named 'peight'`. The reporter also identifies pdm-backend's `editable-backend = "editables"` as affected; Hatchling's exact mode is the supplied reproduction.

The closest history is the editable metadata refactor and hook support shipped in 0.2.5. Neither tracks the loss of editable-only runtime dependencies, and no existing issue or fix specifically tracking that loss was found.

## Draft response

PEP 660 allows editable wheels to add runtime dependencies even when `[project]` metadata is static. uv can use that static metadata before asking the backend for editable metadata, so it can leave `editables` out of the resolution even though the wheel requires it. The 0.2.4-to-0.2.5 change you observed matches the refactor in astral-sh/uv#3869: the static path can return before reaching the hook added in astral-sh/uv#3870. As a workaround, include `editables~=0.3` explicitly alongside the editable requirement for `uv pip install -e`, or in a dependency group included by `uv sync`.

## Classification

This is a correctness bug, not a request to add support for a new hook. PEP 660 permits editable wheels to add requirements for their runtime mechanisms, and the current source has a path that resolves an editable from static project metadata without consulting that wheel or its metadata hook. The report's fresh-environment version sweep found that the same input works in 0.2.4 and fails from 0.2.5 through 0.13.13. The tag comparison and source support that regression window; the version sweep itself was not independently rerun. No existing discussion or PR tracks the same regression.

## Related

- astral-sh/uv#3869 — **Merged: Remove special-casing for editable requirements.** In the 0.2.5 tag comparison, this replaces the dedicated editable build-and-resolve path with the generic source-tree path, where valid static metadata can be returned before consulting the backend. This is historical context for the regression, not a fix for it.
- astral-sh/uv#3870 — **Merged: Add support for `prepare_metadata_for_build_editable` hook.** Also released in 0.2.5, this adds the correct hook when uv consults the backend. It does not change the earlier static metadata return, so hook support alone does not address the report.
- astral-sh/uv#2695 — **Closed: Add metadata-only paths for editables.** Closed by astral-sh/uv#3869, it describes sharing the source-tree metadata shortcuts to avoid always building an editable wheel. It tracks the optimization, not the correctness of dependencies added only by an editable wheel.

## Supporting evidence

- **Standard:** PEP 660's “What to put in the wheel” section permits editable wheels to add `Requires-Dist` entries needed by the editable mechanism at runtime; `editables` is its example. The report states that both Hatchling's metadata hook and its finished editable wheel declare the requirement.
- **Current checkout:** `crates/uv-distribution/src/source/mod.rs:1518` returns successful `StaticMetadata::read` results before backend metadata generation. `crates/uv-pypi-types/src/metadata/metadata_resolver.rs:229` constructs `requires_dist` from the project dependencies and optional dependencies. The backend path instead selects `BuildKind::Editable` and dispatches the corresponding metadata hook in `crates/uv-build-frontend/src/lib.rs:866`.
- **Release history:** The 0.2.4 tag has a dedicated `build_editable` path. The 0.2.5 tag (released May 28, 2024) includes both PRs and returns static `pyproject.toml` metadata before selecting the backend build kind. A regression test should exercise a statically declared editable project whose wheel adds a dependency, and verify both the resulting resolution and importability.

## Search scope

Searched open and closed issues and open, closed-unmerged, and merged PRs on astral-sh/uv, including a paginated PR search when keyword results missed known PRs. Literal terms covered `editables`, `dev-mode-exact`, `editable-backend`, `_editable_impl_peight`, `ModuleNotFoundError`, `Requires-Dist`, and the editable hook. Conceptual searches covered missing dependencies after successful editable installs, lockfile omissions, and metadata differences without package, platform, or version constraints. Fix-oriented searches covered static metadata, PEP 660, and the 0.2.4-to-0.2.5 release changes. Candidate comments and linked fixes were reviewed.

Two close lookalikes are not duplicates: astral-sh/uv#21824 concerns malformed Hatchling metadata that hides already-declared requirements, rather than uv bypassing valid editable metadata; astral-sh/uv#2130 and its fix astral-sh/uv#2645 concern dynamic metadata from Hatchling for a non-editable wheel. The open Hatchling issue astral-sh/uv#12626 concerns a build-time path-rewrite error, not a successful install missing a runtime dependency.
