# uv cache prune --ci keeps pre-built wheel files that a hardlinked environment still uses (0.14.0, Windows)

Issue astral-sh/uv#24194

## Summary

On Windows 11 x86-64 with CPython 3.13.15, the reporter installed a pre-built NumPy wheel into a fresh `.venv` and ran `uv cache prune --ci` with the environment still present. On uv 0.14.0, the default hardlink install left 40.9 MB in the cache, including 39.7 MB in `files-v0`. Copy mode on 0.14.0 and the default install on 0.13.13 each left about 1.2 MB of index metadata. The reporter also saw a Windows GitHub Actions cache grow from under 1 MB to about 200 MB compressed.

When pruning is enabled, `setup-uv` runs `uv cache prune --ci` before saving the cache. astral-sh/setup-uv#967 changed the default of `prune-cache` to false. [Cache save and prune command](https://github.com/astral-sh/setup-uv/blob/main/src/save-cache.ts#L60-L128)

## Classification

**Bug.** The documented CI pruning behavior is to remove pre-built wheels and unpacked source distributions while retaining wheels built from source. uv 0.14.0 made content-addressed caching the default, exposing the file retention to default hardlink installs on Windows. In uv 0.13.13, the same retention only appeared in the reproduction after opting into the content-addressed cache. [CI cache documentation](https://github.com/astral-sh/uv/blob/0.14.0/docs/concepts/cache.md#caching-in-continuous-integration) · [uv 0.14.0 release notes](https://github.com/astral-sh/uv/releases/tag/0.14.0)

## Reproduction

**Reproducible.** The pre-built wheel file retention reproduced on Linux x86-64 on ext4, with CPython 3.13.15 and the pre-built NumPy 2.5.5 wheel from PyPI. Each run used a fresh `.venv` and an empty cache on the same filesystem. The uv 0.14.0 and 0.13.13 executables came from the official release archives. Native Windows execution and the GitHub Actions cache sizes remain unverified.

With uv 0.14.0 on `PATH` and `PYTHON_313` set to the absolute path of a CPython 3.13.15 executable, run the following in a fresh shell.

```sh
repro_dir=$(mktemp -d "${TMPDIR:-/tmp}/uv-prune-repro.XXXXXXXX") || exit 1
cd "$repro_dir" || exit 1
export UV_CACHE_DIR="$PWD/cache"
uv --no-config venv --offline --python "$PYTHON_313" .venv
uv --no-config pip install --python .venv --only-binary :all: \
  --index-url https://pypi.org/simple --link-mode hardlink numpy==2.5.5
uv --no-config cache prune --ci
find cache -path 'cache/files-v0/*' -type f -printf '%s\n' | awk '{count++; bytes += $1} END {print count+0, bytes+0}'
.venv/bin/python -B -c 'import numpy; print(numpy.__version__, numpy.arange(4).sum())'
```

The file-store measurement prints `585 52461269`, a logical size of about 50.0 MiB. The NumPy check prints `2.5.5 6`. Repeat in a fresh directory for each comparison, varying only the uv release, `--link-mode`, and the preview feature as shown.

| uv release and install mode | Files in `files-v0` after CI prune | Logical bytes in `files-v0` |
| --- | ---: | ---: |
| 0.14.0, explicit hardlink | 585 | 52,461,269 |
| 0.14.0, explicit copy | 0 | 0 |
| 0.13.13, explicit hardlink, default features | 0 | 0 |
| 0.13.13, explicit hardlink with `--preview-features content-addressed-cache` | 902 | 52,672,445 |
| 0.14.0, default link mode on this ext4 filesystem | 585 | 52,461,269 |

With uv 0.14.0 in hardlink mode, the prune removed the wheel entry and its unpacked `archive-v0` directory. All 585 `files-v0` objects still shared inodes with files in `.venv`, and their link counts dropped from three to two. After `uv --no-config pip uninstall --python .venv numpy`, a second `uv --no-config cache prune --ci` removed all 585 objects. This matches the release implementation, which sweeps unreferenced archives and deletes file-store objects when their link count is one. The copy-mode run confirms the reporter's workaround with a fresh install. [Archive cleanup](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/lib.rs#L859-L878) · [File-store cleanup](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/lib.rs#L677-L704) · [0.13.13 feature gate](https://github.com/astral-sh/uv/blob/0.13.13/crates/uv-distribution/src/distribution_database.rs#L87-L91)

The Windows default is hardlink. The Linux default requests clone, but the default-mode run on ext4 produced hardlinks, as confirmed by shared inodes. The reporter's small cache on GitHub's Ubuntu runners remains unverified. [Default link modes](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-fs/src/link.rs#L39-L50)

The original `crates/uv/tests/build/cache_prune.rs::prune_unzipped` covered offline reinstall after CI pruning. It checked whether the wheel was still available for install, so hardlinked payloads could remain in `files-v0` undetected. The neighboring `crates/uv/tests/build/cache.rs::binary_payloads_use_archive_file_store` covers external hardlinks during package-specific cache clean and plain prune. [CI prune test](https://github.com/astral-sh/uv/blob/43f00e4/crates/uv/tests/build/cache_prune.rs#L345) · [External hardlink test](https://github.com/astral-sh/uv/blob/43f00e4/crates/uv/tests/build/cache.rs#L1059)

## Fix

`CacheCleanup::prune` now removes the `files-v0` bucket during CI pruning. That bucket deduplicates files in unpacked wheels. Removing its paths leaves the environment's hardlinks intact. The compressed `.whl` files built from source remain in the source-distribution bucket.

The parent `prune_ci_hardlinked_wheel` test passed with its original assertion that a pre-built wheel payload remained in the file store. It now verifies that the file is hardlinked before pruning, is absent from the cache afterward, and is still readable in the installed environment. The existing `prune_unzipped` test now also checks an unpacked payload from an `idna` wheel built from source. The file-store entry shared with the environment must disappear, the built wheel must reinstall offline, and the pre-built `iniconfig` wheel still requires a download. Both updated tests failed at the retained file-store entry before the production change and passed afterward.

Six focused Linux debug-profile integration tests passed, including the two updated regressions, the empty CI cache check, plain prune's hardlink accounting, package-specific clean, and archive reuse. The existing `uv-cache` test for CI pruning with wheel symlinks also passed. A separate run of the patched debug binary with CPython 3.13.15 and the pre-built NumPy 2.5.5 wheel reduced the file store from 585 objects to zero. NumPy still imported and calculated an array sum in the original environment. Windows x86-64 cross-target Clippy passed for `uv-cache` with the Clang backend using Clang’s intrinsic headers. `cargo fmt --all --check` and `git diff --check` passed.

## Related

- astral-sh/uv-dev#3803 added the parent regression test for the retained pre-built payload.
- astral-sh/uv#21327 introduced `files-v0`, archive hardlinks, and the file-store sweep based on link count.
- astral-sh/uv#23819 made content-addressed caching the default in uv 0.14.0.
- astral-sh/uv#5391 implemented CI pruning after the request in astral-sh/uv#5282 to remove unpacked wheel files before uploading a CI cache.
- astral-sh/uv#16008 requests link-based eviction for plain prune after environments are deleted. astral-sh/uv#18779 and astral-sh/uv#20925 concern reclaimed-space reporting. astral-sh/uv#24191 concerns an installation failure at the NTFS hardlink limit.

Pull request: https://github.com/astral-sh/uv-dev/pull/3804
