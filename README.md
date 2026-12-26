# How to update lock-file with tool.uv.sources git commit?

Issue astral-sh/uv#24223

Classification **question**

## Summary

The reporter wants to test Python 3.15 in CI with an unreleased `kornia-rs` commit and a committed lockfile. Their project uses a Git source with `rev = "4ada5a7554ffe4d373b39c611e55ddc47bcd3294"` and `subdirectory = "kornia-py"`. On uv 0.13.5 for macOS arm64, they report that `uv lock --upgrade-package kornia-rs` keeps version `0.2.1`, which is also the PyPI release they were trying to replace. They provided the source declaration and version, leaving the locked `source` and command output unknown.

The closest reports explain how Git sources determine package versions and cover stale commit selection for packages sharing a moving Git reference. A merged change enforces exact commit pins. The reported version alone leaves the selected source undetermined.

## Draft response

Your `tool.uv.sources` entry already pins the Git commit. Run `uv lock` after saving `pyproject.toml` and check the `kornia-rs` entry in `uv.lock`. Its `source` should contain a Git URL ending in the pinned SHA. The `version` field comes from the package’s metadata, so it can stay the same when the source changes.

The Cargo workspace at that commit declares `0.2.0`. If the entry still shows `0.2.1`, points to PyPI, or records a different commit after relocking, please share that entry and the output of `uv lock`.

Once the lock records the expected SHA, commit `pyproject.toml` and `uv.lock` and run `uv sync --locked --python 3.15` in CI with the package’s Rust build toolchain available.

## Classification

The report asks how to lock an unreleased Git commit, which uv supports. A synthetic test with the published Linux build of uv 0.13.5 switched a subdirectory dependency from a registry to its exact Git revision with both `uv lock` and `uv lock --upgrade-package`, while the package version stayed at `0.2.1`. The reporter’s lock entry and command output are still needed to verify what uv selected for `kornia-rs` on macOS.

The source declaration is sufficient to request a full Git commit and a package subdirectory. `uv lock` updates the lock from the project declarations. The `source` field records the Git repository and the resolved SHA, while `version` records the Python package version. The documented upgrade flags also let callers refresh a moving branch, which is a separate case from changing an explicit commit pin. [Git dependency sources](https://docs.astral.sh/uv/concepts/projects/dependencies/#git) · [Locking and sync](https://docs.astral.sh/uv/concepts/projects/sync/)

The pinned upstream commit is the Python 3.15 and 3.15t support change. The Python project declares a dynamic version and uses Maturin. Its crate inherits workspace version `0.2.0`. PyPI’s `0.2.1` release lists wheels through CPython 3.14 and has no source distribution. [Upstream commit](https://github.com/kornia/kornia-rs/commit/4ada5a7554ffe4d373b39c611e55ddc47bcd3294) · [Python project](https://github.com/kornia/kornia-rs/blob/4ada5a7554ffe4d373b39c611e55ddc47bcd3294/kornia-py/pyproject.toml) · [Workspace manifest](https://github.com/kornia/kornia-rs/blob/4ada5a7554ffe4d373b39c611e55ddc47bcd3294/Cargo.toml) · [PyPI release files](https://pypi.org/project/kornia-rs/0.2.1/#files)

## Related

- astral-sh/uv#16343 (closed). A maintainer confirmed that an explicit Git URL takes precedence over an index and that the selected checkout supplies the package version. That report used a version-qualified upgrade to try to select an older commit from a branch. This report supplies the exact commit.
- astral-sh/uv#14954 (open). A maintainer reproduced the same command retaining an old commit when other packages from the same repository remain locked to it. That report refreshes a moving branch for several packages. This report shows one subdirectory dependency pinned to a full commit.
- astral-sh/uv#21224 (merged). This change makes a full SHA select an exact commit and rejects a locked Git source whose resolved commit disagrees with its full revision. It shipped before uv 0.13.5. Checking the locked SHA would show whether the new report involves that behavior.

## Search scope

Used authenticated gh to search open and closed astral-sh/uv issues for kornia-rs, kornia-py, the full SHA, uv 0.13.5 and its build identifier, Python 3.15 wheels, and the exact configuration and command. Broader searches covered registry-to-Git source changes, unchanged versions, subdirectories, moving references, and full commit pins. Searched open, closed, and merged pull requests by keyword and checked the pull request lists around uv 0.13.5. Followed maintainer comments and references. Ruled out astral-sh/uv#14684, which points to the shared-repository case in astral-sh/uv#14954, astral-sh/uv#8050, which concerns `--locked` accepting an already inconsistent Git lockfile, and astral-sh/uv#12445, which concerns interpreter discovery for a free-threaded 3.13 environment. The merged changes in astral-sh/uv#22464 and astral-sh/uv#22466 are already in 0.13.5 and cover installed-package reuse and exact-revision parsing.
