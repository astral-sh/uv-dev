# How to update lock-file with tool.uv.sources git commit?

Issue astral-sh/uv#24223

## Summary

The reporter wants to test Python 3.15 in CI using a pinned, unreleased `kornia-rs` commit. Their project originally declared `kornia`, which brought in `kornia-rs` transitively. The initial TOML excerpt showed `kornia-rs` as a direct dependency, which obscured that distinction. On macOS 27 arm64 with uv 0.13.5 (46776a95d 2026-10-21 aarch64-apple-darwin), `kornia-rs` stayed at PyPI version `0.2.1` after both `uv lock --upgrade-package kornia-rs` and `uv lock --refresh-package kornia-rs`. The reporter confirmed that adding `kornia-rs` directly made the Git source take effect. They also reported that naming `kornia-rs` in `constraint-dependencies` with the same Git source appeared to work while keeping it transitive.

## Classification

Question (original triage). The clarified setup matches the current scope of `[tool.uv.sources]`. uv applies these entries to declared requirements. Here the `kornia-rs` requirement came from `kornia`’s registry metadata. `--upgrade-package kornia-rs` asks uv to reconsider the locked version using the effective requirements. Applying a source to an indirect dependency is already tracked in astral-sh/uv#9446. [Git dependency sources](https://docs.astral.sh/uv/concepts/projects/dependencies/#git) · [Locking and sync](https://docs.astral.sh/uv/concepts/projects/sync/)

The reported commit adds Python 3.15 and 3.15t support. Its Python project uses Maturin and declares a dynamic version. Its crate inherits workspace version `0.2.0`. PyPI's `0.2.1` release has wheels through CPython 3.14 and lacks a source distribution. [Upstream commit](https://github.com/kornia/kornia-rs/commit/4ada5a7554ffe4d373b39c611e55ddc47bcd3294) · [Python project](https://github.com/kornia/kornia-rs/blob/4ada5a7554ffe4d373b39c611e55ddc47bcd3294/kornia-py/pyproject.toml) · [Cargo workspace manifest](https://github.com/kornia/kornia-rs/blob/4ada5a7554ffe4d373b39c611e55ddc47bcd3294/Cargo.toml) · [PyPI release files](https://pypi.org/project/kornia-rs/0.2.1/#files)

## Reproduction

Outcome `not_reproducible` for the initial direct-dependency example. The Linux x86_64 runs used the installed uv 0.13.12 and the published Linux build of uv 0.13.5 with the actual Git repo and revision. The fixture used temporary project files and caches and declared `kornia-rs` directly. This exercised the source configuration that worked for the reporter, leaving the transitive-only setup outside the scope of those runs.

```toml
[project]
name = "triage-kornia"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = ["kornia-rs"]
```

Ran `uv lock --python "$python"`, where `$python` was the path to the test interpreter. This initially recorded version `0.2.1` from `https://pypi.org/simple`. Then added the source and ran `uv lock --python "$python" --upgrade-package kornia-rs`.

```toml
[tool.uv.sources]
kornia-rs = { git = "https://github.com/kornia/kornia-rs", rev = "4ada5a7554ffe4d373b39c611e55ddc47bcd3294", subdirectory = "kornia-py" }
```

Both uv versions on CPython 3.12.3 and uv 0.13.5 on CPython 3.15.0 printed `Updated kornia-rs v0.2.1 -> v0.2.0 (4ada5a75)` and wrote this entry.

```toml
[[package]]
name = "kornia-rs"
version = "0.2.0"
source = { git = "https://github.com/kornia/kornia-rs?subdirectory=kornia-py&rev=4ada5a7554ffe4d373b39c611e55ddc47bcd3294#4ada5a7554ffe4d373b39c611e55ddc47bcd3294" }
```

With uv 0.13.5 on CPython 3.15.0, plain `uv lock --python "$python"` also switched an existing registry lock to the same Git entry. `uv lock --python "$python" --locked` accepted it, and `uv sync --locked --python "$python" --dry-run` planned to install from the pinned commit. The dry run did not build or install the Rust extension. Adding `--no-sources` to the upgrade command in a separate run kept PyPI's `0.2.1`.

Existing integration coverage in `crates/uv/tests/lock/lock.rs` exercises the relevant pieces:

- `lock_sdist_git` changes a `[tool.uv.sources]` Git dependency from a tag to a full SHA, then changes the SHA and verifies that plain `uv lock` updates the locked commit while keeping the package version.
- `lock_sdist_git_subdirectory` checks that a PEP 508 Git requirement with a subdirectory locks both the subdirectory and the full SHA, and installs from that source with `--frozen`.
- `lock_git_sha` refreshes a moving branch with `--upgrade-package` and checks that the SHA changes while the version stays the same.
- `lock_no_sources` checks that `uv lock --no-sources` changes a local source declared in `[tool.uv.sources]` to its registry package.

## Reported workaround

Declare `kornia-rs` directly alongside `kornia`. On the Git source, keep the full revision and `kornia-py` subdirectory. The reporter used `python_version >= '3.15'` on the source so older interpreters can use PyPI. [Platform-specific sources](https://docs.astral.sh/uv/concepts/projects/dependencies/#platform-specific-sources)

```toml
[project]
dependencies = ["kornia", "kornia-rs"]

[tool.uv.sources]
kornia-rs = { git = "https://github.com/kornia/kornia-rs", rev = "4ada5a7554ffe4d373b39c611e55ddc47bcd3294", subdirectory = "kornia-py", marker = "python_version >= '3.15'" }
```

After `uv lock --upgrade-package kornia-rs`, the reporter's lockfile showed `kornia` 0.9.2 depending on `kornia-rs` 0.2.0 from PyPI below Python 3.15 and on `kornia-rs` 0.2.0 from the pinned Git commit on Python 3.15 and later. The shared version makes the source and marker fields the useful checks for this lock.

## Constraint-based workaround

The reporter said this configuration appeared to work with `kornia` as the sole direct dependency. uv applies the Git source to the named constraint when `kornia` pulls in `kornia-rs`. The marker limits the Git source to Python 3.15 and later. Put the constraint in the workspace root `pyproject.toml`. The `lock_project_with_constraint_sources` integration test covers the same mechanism using a wheel URL for a transitive dependency. [Dependency constraints](https://docs.astral.sh/uv/concepts/resolution/#dependency-constraints) · [Constraint setting](https://docs.astral.sh/uv/reference/settings/#constraint-dependencies)

```toml
[project]
dependencies = ["kornia"]

[tool.uv]
constraint-dependencies = ["kornia-rs"]

[tool.uv.sources]
kornia-rs = { git = "https://github.com/kornia/kornia-rs", rev = "4ada5a7554ffe4d373b39c611e55ddc47bcd3294", subdirectory = "kornia-py", marker = "python_version >= '3.15'" }
```

The reporter shared the configuration. The lock entries for this variant are still unknown. To verify the result, check that the `kornia` dependency edge records the pinned SHA on Python 3.15 and later and the registry source below 3.15 if the project's Python range includes both.

The reporter's attempt to put the Git URL directly in `constraint-dependencies` failed. The exact requirement and diagnostic are unknown. uv documents URL constraints, and `lock_sdist_git_subdirectory` exercises a Git requirement that combines a revision and subdirectory as `git+https://…@<rev>#subdirectory=<path>`. The inline form with a Python marker remains unverified for this project. [URL dependencies](https://docs.astral.sh/uv/reference/internals/resolver/#url-dependencies)

## Related

- astral-sh/uv#9446 (open). Tracks applying `[tool.uv.sources]` to indirect dependencies. A maintainer suggested declaring the dependency directly, which matches the reporter's working setup.
- astral-sh/uv#13829 (open). Tracks warning when a source declaration can never apply, including when the package has no matching dependency declaration.
- astral-sh/uv#9455 (merged). Added support for applying `[tool.uv.sources]` to constraints and overrides, which the named-constraint workaround uses.
- astral-sh/uv#16343 (closed). A maintainer confirmed that an explicit Git URL takes precedence over an index and that the selected checkout supplies the package version. That report used a version-qualified upgrade to try to select an older commit from a branch.
- astral-sh/uv#14954 (open). A maintainer reproduced an upgrade retaining an old commit when other packages from the same repository remain locked to it. That report refreshes a moving branch for several packages.
- astral-sh/uv#21224 (merged before uv 0.13.5). A full SHA selects an exact commit. uv rejects a locked Git source whose resolved commit disagrees with its full revision.

## Search scope

The follow-up search covered source overrides for indirect dependencies and package-specific upgrades. astral-sh/uv#11388 was closed as a duplicate of astral-sh/uv#9446. astral-sh/uv#18892 confirms the limitation in the context of platform-marked index sources.

The issue search covered names and revisions from the report, uv 0.13.5, Python 3.15 wheels, registry-to-Git changes, unchanged package versions, subdirectories, moving references, and full commit pins. Other results included astral-sh/uv#14684, which points to the shared-repository case in astral-sh/uv#14954, astral-sh/uv#8050 on validation of an inconsistent Git lockfile, and astral-sh/uv#12445 on interpreter discovery for free-threaded Python 3.13. The installed-package reuse and exact-revision parsing changes in astral-sh/uv#22464 and astral-sh/uv#22466 shipped before uv 0.13.5.
