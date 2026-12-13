# `uv-cache`: `CacheEntry::lock` and `CacheShard::lock` call blocking `fs_err::create_dir_all` on Tokio workers

Issue: astral-sh/uv#23747

Classification: bug

## Summary

Both async cache lock helpers synchronously create directories before requesting an exclusive file lock. The wheel-download path and source-build paths call these helpers, so slow directory creation can stall other tasks on the async runtime. The closest prior work covers contended lock waits, other blocking filesystem calls, and the wheel-lock call site; none addresses directory creation in these two helpers.

## Draft response

Thanks for pointing this out. Both helpers call synchronous `create_dir_all` before awaiting the lock, so a slow filesystem can stall other async work during that step. The next step is to use `fs_err::tokio::create_dir_all(...).await` in both helpers while keeping the existing lock behavior. That addresses directory creation, not the contention deadlock tracked in astral-sh/uv#22348.

## Classification

This is a bug in the existing async cache path: both helpers synchronously create directories on the thread polling the future before it can yield. The source confirms that blocking behavior, but the report supplies no reproduction or measurement of user-visible latency, and does not establish that this causes any particular hang. None of the related work tracks or previously fixed these two calls.

## Related

- astral-sh/uv#22348 (open issue): Shares the wheel-cache lock path, but the reported cold-cache build deadlock concerns contended file-lock waiters exhausting Tokio's blocking pool, not directory creation blocking the async runtime before lock acquisition.
- astral-sh/uv#22465 (open pull request): Linked fix for astral-sh/uv#22348. Its patch only changes `uv-fs` lock waiting to retry `try_lock` with async backoff; it does not change either `uv-cache` directory-creation call.
- astral-sh/uv#23746 (open issue): Reports the same sync-I/O-on-async-runtime pattern in cache-related work, but concerns `fs_err::rename` in `uv-fs` persistence and retry helpers rather than pre-lock directory creation.
- astral-sh/uv#19429 (open issue): Tracks synchronous temporary-file creation from async code. It is precedent for classifying the blocking behavior as a bug, but its scope is temporary files, not the cache-lock directory creation.
- astral-sh/uv#21379 (merged pull request): Extended use of the per-wheel lock to coordinate concurrent remote wheel downloads on all platforms. It calls the existing cache-entry lock helper but did not edit either directory-creation call.

## Source evidence

- At checkout `ef6938584465a296df0ea5bd901147747e274411`, `crates/uv-cache/src/lib.rs:94` creates the cache entry's parent and `crates/uv-cache/src/lib.rs:128` creates the shard directory before awaiting `LockedFile::acquire`.
- `crates/uv-distribution/src/distribution_database.rs:189` awaits the entry lock for wheels; `crates/uv-distribution/src/source/mod.rs:674` awaits the shard lock before fetching a source-distribution revision. The CLI uses a current-thread Tokio runtime at `crates/uv/src/lib.rs:3119`.
- `crates/uv-cache/Cargo.toml:31` already enables `fs-err`'s Tokio feature, and `crates/uv-distribution/src/source/validated_archive.rs:125` uses the proposed async directory helper. `LockedFile::acquire` separately opens or creates the lock file synchronously at `crates/uv-fs/src/locked_file.rs:273`; changing directory creation alone does not move all lock setup off the async runtime.

## Search scope

Authenticated GitHub searches covered open and closed issues and open, closed, and merged pull requests. Literal terms covered both lock methods, both `create_dir_all` forms, and `LockedFile::acquire`. Symptom searches covered slow or network-backed caches, parallel downloads and builds, and cache-lock stalls; separate mechanism and fix searches covered Tokio worker blocking, `spawn_blocking`, async filesystem I/O, and cache-lock changes. PR metadata, patches, comments, and linked discussions supplemented search results.

The similar NFS cache-lock regression in astral-sh/uv#18061 and its merged revert astral-sh/uv#18071 concern `EBADF` during exclusive locking, not a stall before locking. The temporary-file PRs astral-sh/uv#20089 and astral-sh/uv#20513 do not change either helper. The blocking-task change in astral-sh/uv#21675 and its revert astral-sh/uv#22051 scoped directory creation to HTTP cache writes, not these locks.
