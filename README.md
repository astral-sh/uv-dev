# uv cache prune --ci keeps pre-built wheel files that a hardlinked environment still uses (0.14.0, Windows)

Issue astral-sh/uv#24194

Classification **bug**

## Summary

On Windows 11 x86-64 with Python 3.13.15, the reporter installed a pre-built NumPy wheel into a fresh `.venv` using a separate cache and left the environment in place while running `uv cache prune --ci`. With uv 0.14.0 and the default hardlink mode, 40.9 MB remained, including 39.7 MB in `files-v0`. The same procedure left 1.2 MB in `simple-v28` with either uv 0.14.0 in copy mode or uv 0.13.13 in its default mode. The reporter also saw a Windows Actions cache grow from under 1 MB to about 200 MB compressed.

astral-sh/uv#21327 introduced the file-store cleanup rule, astral-sh/uv#23819 made the cache layout the default in 0.14.0, and astral-sh/uv#5391 implemented the CI pruning behavior requested in astral-sh/uv#5282.

## Draft response

You’ve hit a regression in uv 0.14.0. `uv cache prune --ci` removes the downloaded wheel’s archive, then keeps its shared files in `files-v0` when your `.venv` still hardlinks them. Windows uses hardlink installs by default. For now, set `UV_LINK_MODE=copy` before installing into a fresh environment in the Windows job. Your PowerShell example gives us a regression test that can check both that the cached files are removed and that NumPy still imports from the existing environment.

## Classification

This is a 0.14.0 regression in documented CI pruning. Content-addressed caching became the default in that release, and the release source shows that surviving environment hardlinks prevent downloaded wheel files from being removed from `files-v0`. The reported Windows measurements were not independently reproduced.

## Related

- astral-sh/uv#21327 (merged pull request) — Deduplicate all files in the wheel cache. Introduced the shared `files-v0` store, archive hardlinks, and the prune sweep that deletes file objects only when their link count drops to one.
- astral-sh/uv#23819 (merged pull request) — Stabilize the content-addressed cache. Made content-addressed caching the default in 0.14.0, exposing the existing file-store cleanup rule to default hardlink installs on Windows.
- astral-sh/uv#5391 (merged pull request) — Add `--ci` mode to `uv cache prune`. Established that CI pruning removes pre-built wheels and retains locally built wheels to keep persisted caches small.
- astral-sh/uv#5282 (closed issue) — Add `--extracted` flag to `uv cache prune` to remove unzipped wheels. The original request to strip extracted wheel files before uploading a CI cache led to astral-sh/uv#5391. It predates `files-v0` and the hardlink retention regression.

## Supporting evidence

- The 0.14.0 cache docs say CI pruning removes all pre-built wheels and unpacked source distributions and retains wheels built from source. [Caching in continuous integration](https://github.com/astral-sh/uv/blob/0.14.0/docs/concepts/cache.md#caching-in-continuous-integration)
- The release implementation clears the pre-built wheel entries, removes the now-unreferenced archive directories, then sweeps `files-v0`. An eligible payload file can still have two names after archive deletion, one in `files-v0` and one in `.venv`. The sweep keeps that file because it only removes objects with a link count of one. Unlinking the cache name would leave the environment’s hardlink to the data intact. [Archive cleanup](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/lib.rs#L859-L878) · [File-store cleanup](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cache/src/lib.rs#L677-L701)
- In 0.13.13, content-addressed caching was opt-in. The 0.14.0 release made it the default. The 0.14.0 installer defaults to hardlinks on Windows and clones on Linux. The reporter’s Ubuntu runner observation remains unverified. [0.13.13 feature gate](https://github.com/astral-sh/uv/blob/0.13.13/crates/uv-distribution/src/distribution_database.rs#L87-L91) · [0.14.0 release notes](https://github.com/astral-sh/uv/releases/tag/0.14.0) · [Default link modes](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-fs/src/link.rs#L39-L50)
- When pruning is enabled, `setup-uv` runs `uv cache prune --ci` before saving the cache directory. astral-sh/setup-uv#967 changed `prune-cache` to default to false. The standalone report demonstrates the same retention without the action. [Post-job cache save](https://github.com/astral-sh/setup-uv/blob/main/src/save-cache.ts#L60-L92) · [Prune command](https://github.com/astral-sh/setup-uv/blob/main/src/save-cache.ts#L114-L128)

The existing `prune_unzipped` test covers offline reuse of a source-built wheel and the need to download a pre-built wheel again. The reported regression calls for checking the remaining file-store entries with the hardlinked environment still present. [Existing CI prune test](https://github.com/astral-sh/uv/blob/43f00e4/crates/uv/tests/build/cache_prune.rs#L345)

## Search scope

Searched open and closed uv issues and open, closed, and merged PRs for `uv cache prune --ci`, pre-built wheels, `setup-uv`, the reported removal output, `files-v0`, and `prune_archive_files`. Broader searches covered unpacked wheel retention, CI cache size, link counts, and content-addressed caching without NumPy or Windows qualifiers. PR keyword searches returned no matches, so I checked recent PR listings, release notes, cache commit history, and references in maintainer comments. No existing tracker or fix for this regression surfaced. astral-sh/uv#16008 requests link-based eviction for plain prune after environments are deleted. astral-sh/uv#18779 and astral-sh/uv#20925 concern reclaimed-space reporting. astral-sh/uv#24191 concerns installation failure at the NTFS hardlink limit.
