# How to update lock-file with tool.uv.sources git commit?

Issue astral-sh/uv#24223

## Summary

The reporter wants to test Python 3.15 in CI using an unreleased `kornia-rs` commit and a committed lockfile. They configured a full Git revision and the `kornia-py` subdirectory in `[tool.uv.sources]`. On macOS 27 arm64 with uv 0.13.5 (46776a95d 2026-10-21 aarch64-apple-darwin), the reporter supplied a `uv.lock` entry for `kornia-rs` version `0.2.1` with `source = { registry = "https://pypi.org/simple" }`. They report that the entry stayed on PyPI after both `uv lock --upgrade-package kornia-rs` and `uv lock --refresh-package kornia-rs`. Python 3.15 is the CI target. The interpreter used for locking and the command output are still unknown.

## Classification

Question (original triage). The supplied lock entry establishes that uv selected PyPI in the reporter's setup. With the unmarked Git override active for this dependency, uv should select the pinned commit, as it did in the Linux reproduction. Whether that override was active in the reporter's project remains open. The package's metadata supplies its `version`, and a `source.git` URL records the selected commit after `#`. [Git dependency sources](https://docs.astral.sh/uv/concepts/projects/dependencies/#git) · [Locking and sync](https://docs.astral.sh/uv/concepts/projects/sync/)

The reported commit adds Python 3.15 and 3.15t support. Its Python project uses Maturin and declares a dynamic version. Its crate inherits workspace version `0.2.0`. PyPI's `0.2.1` release has wheels through CPython 3.14 and lacks a source distribution. [Upstream commit](https://github.com/kornia/kornia-rs/commit/4ada5a7554ffe4d373b39c611e55ddc47bcd3294) · [Python project](https://github.com/kornia/kornia-rs/blob/4ada5a7554ffe4d373b39c611e55ddc47bcd3294/kornia-py/pyproject.toml) · [Cargo workspace manifest](https://github.com/kornia/kornia-rs/blob/4ada5a7554ffe4d373b39c611e55ddc47bcd3294/Cargo.toml) · [PyPI release files](https://pypi.org/project/kornia-rs/0.2.1/#files)

## Reproduction

Outcome `not_reproducible`. Ran on Linux x86_64 with the installed uv 0.13.12 and the published Linux build of uv 0.13.5. Used the actual Git repo and revision, with project files and caches in a temporary directory. The fixture used `requires-python = ">=3.12"` and a single project dependency.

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

With uv 0.13.5 on CPython 3.15.0, plain `uv lock --python "$python"` also switched an existing registry lock to the same Git entry. `uv lock --python "$python" --locked` accepted it, and `uv sync --locked --python "$python" --dry-run` planned to install from the pinned commit. The dry run did not build or install the Rust extension. Adding `--no-sources` to the upgrade command in a separate run kept PyPI's `0.2.1`. The report does not establish that sources were disabled on macOS.

To investigate the macOS result, check the full lock command output, the interpreter used, the working directory, and the effective project or workspace configuration. Verify that the Git declaration is in the project that declares the dependency and check whether settings or environment variables disable sources for `kornia-rs`.

Existing integration coverage in `crates/uv/tests/lock/lock.rs` exercises the relevant pieces:

- `lock_sdist_git` changes a `[tool.uv.sources]` Git dependency from a tag to a full SHA, then changes the SHA and verifies that plain `uv lock` updates the locked commit while keeping the package version.
- `lock_sdist_git_subdirectory` checks that a PEP 508 Git requirement with a subdirectory locks both the subdirectory and the full SHA, and installs from that source with `--frozen`.
- `lock_git_sha` refreshes a moving branch with `--upgrade-package` and checks that the SHA changes while the version stays the same.
- `lock_no_sources` checks that `uv lock --no-sources` changes a local source declared in `[tool.uv.sources]` to its registry package.

## Python 3.15-only Git source

The reporter is also open to using the Git source only on Python 3.15. uv supports a source marker for this. Adding `marker = "python_version == '3.15'"` to the existing Git entry selects it for Python 3.15 and lets the dependency use the default index outside that marker. Keep the dependency itself unmarked if it is needed on the other interpreter versions. This configuration assumes uv reads the source declaration. [Platform-specific sources](https://docs.astral.sh/uv/concepts/projects/dependencies/#platform-specific-sources)

## Related

- astral-sh/uv#16343 (closed). A maintainer confirmed that an explicit Git URL takes precedence over an index and that the selected checkout supplies the package version. That report used a version-qualified upgrade to try to select an older commit from a branch.
- astral-sh/uv#14954 (open). A maintainer reproduced an upgrade retaining an old commit when other packages from the same repository remain locked to it. That report refreshes a moving branch for several packages.
- astral-sh/uv#21224 (merged before uv 0.13.5). A full SHA selects an exact commit. uv rejects a locked Git source whose resolved commit disagrees with its full revision.

## Search scope

The issue search covered names and revisions from the report, uv 0.13.5, Python 3.15 wheels, registry-to-Git changes, unchanged package versions, subdirectories, moving references, and full commit pins. Other results included astral-sh/uv#14684, which points to the shared-repository case in astral-sh/uv#14954, astral-sh/uv#8050 on validation of an inconsistent Git lockfile, and astral-sh/uv#12445 on interpreter discovery for free-threaded Python 3.13. The installed-package reuse and exact-revision parsing changes in astral-sh/uv#22464 and astral-sh/uv#22466 shipped before uv 0.13.5.
