# `uv-cache`: `CacheEntry::lock` and `CacheShard::lock` call blocking `fs_err::create_dir_all` on Tokio workers

Issue: astral-sh/uv#23747

Classification: bug

## Summary

Both async cache lock helpers make synchronous directory-creation calls before requesting an exclusive lock. A traced install reproduced the calls on `main2`, the thread that drives uv's current-thread Tokio runtime, for both a remote wheel and a remote source distribution. The lock attempts themselves ran on a different thread.

## Classification

This is a blocking-I/O bug in the async cache path, not a failed installation or an observed deadlock. The report gives source locations but no command, uv or Python version, platform, or slow-filesystem measurements. Artificial latency confirmed that the runtime thread blocks before attempting the locks; it does not establish how often this matters on real filesystems or explain a particular hang.

## Reproduction

**Reproducible.** Tested with the installed uv 0.13.12 (`x86_64-unknown-linux-gnu`), CPython 3.12.3, and `strace` 6.8 on Ubuntu 24.04.5 LTS (Linux x86-64), using a local temporary cache. The fixture served two synthetic packages over loopback HTTP: a pure-Python `lockwheel-1.0-py3-none-any.whl` and `locksource-1.0.tar.gz`, whose in-tree PEP 517 backend builds a trivial wheel and has no build dependencies. A single install exercised both lock paths without an external index, build isolation, or lock contention.

From a fresh temporary directory, with the fixtures served at `$base` (the loopback HTTP origin):

```sh
export HOME="$PWD/home" TMPDIR="$PWD/tmp" UV_CACHE_DIR="$PWD/cache-base"
mkdir -p "$HOME" "$TMPDIR"
uv --no-config venv --offline --no-python-downloads --python /usr/bin/python3 "$PWD/venv"
RUST_LOG=uv_fs=trace,uv_distribution=debug \
  strace -f -tt -T -yy -e trace=prctl,mkdir,mkdirat,openat,linkat,flock,clock_nanosleep \
  -o baseline.trace uv --no-config pip install --python "$PWD/venv/bin/python" \
  --no-index --no-deps --no-build-isolation \
  "lockwheel @ $base/lockwheel-1.0-py3-none-any.whl" \
  "locksource @ $base/locksource-1.0.tar.gz"
```

- The unmodified run exited 0. The trace identified `main2` by `PR_SET_NAME`: it called `mkdir` on `sdists-v11/url/<digest>` before acquiring that shard's `.lock`, and on `wheels-v8/url/<digest>/lockwheel` immediately before the per-wheel `1.0-py3-none-any.lock` acquisition. The shard directory was created on `main2`; the wheel directory already existed from metadata preparation, but `main2` still called `mkdir` and received `EEXIST`.
- A second run used a fresh environment and cache and an `LD_PRELOAD` wrapper that slept 500 ms immediately before delegating each `mkdir` for exactly those two directory paths, regardless of caller thread. `strace` showed approximately 500 ms sleeps on `main2` before both pre-lock calls, and successful `LOCK_EX|LOCK_NB` operations for those files on other threads afterward. Both packages again installed successfully. This isolates the pre-lock directory calls from any lock wait; it was not a test on a network filesystem.
- `crates/uv/tests/pip_install/pip_install.rs` has `pep_751_install_url_wheel` and `pep_751_install_url_sdist`, which assert successful remote artifact installs from a `pylock.toml` and a successful repeat check. They do not assert which thread runs directory creation or test filesystem latency. No thread-placement assertion for these calls was found in the relevant integration tests.

## Related

- astral-sh/uv#22348 (open issue): Shares the wheel-cache lock path, but the reported cold-cache build deadlock concerns contended file-lock waiters exhausting Tokio's blocking pool, not directory creation blocking the async runtime before lock acquisition.
- astral-sh/uv#22465 (open pull request): Linked fix for astral-sh/uv#22348. Its patch only changes `uv-fs` lock waiting to retry `try_lock` with async backoff; it does not change either `uv-cache` directory-creation call.
- astral-sh/uv#23746 (open issue): Reports the same sync-I/O-on-async-runtime pattern in cache-related work, but concerns `fs_err::rename` in `uv-fs` persistence and retry helpers rather than pre-lock directory creation.
- astral-sh/uv#19429 (open issue): Tracks synchronous temporary-file creation from async code. It is precedent for classifying the blocking behavior as a bug, but its scope is temporary files, not the cache-lock directory creation.
- astral-sh/uv#21379 (merged pull request): Extended use of the per-wheel lock to coordinate concurrent remote wheel downloads on all platforms. It calls the existing cache-entry lock helper but did not edit either directory-creation call.

## Source evidence

- At checkout `ef6938584465a296df0ea5bd901147747e274411`, `crates/uv-cache/src/lib.rs:94` creates the cache entry's parent and `crates/uv-cache/src/lib.rs:128` creates the shard directory before awaiting `LockedFile::acquire`.
- `crates/uv-distribution/src/distribution_database.rs:189` awaits the entry lock for wheels. `crates/uv-distribution/src/source/mod.rs:674` and `crates/uv-distribution/src/source/mod.rs:798` await the shard lock for source builds and metadata. `crates/uv/src/lib.rs:3119` creates a current-thread Tokio runtime, which `crates/uv/src/lib.rs:3135` runs on `main2`.
- `crates/uv-cache/Cargo.toml:31` already enables `fs-err`'s Tokio feature, and `crates/uv-distribution/src/source/validated_archive.rs:125` uses `fs_err::tokio::create_dir_all`. `LockedFile::acquire` separately opens or creates the lock file synchronously at `crates/uv-fs/src/locked_file.rs:273`; changing directory creation alone does not move all lock setup off the async runtime.

## Search scope

Authenticated GitHub searches covered open and closed issues and open, closed, and merged pull requests. Literal terms covered both lock methods, both `create_dir_all` forms, and `LockedFile::acquire`. Symptom searches covered slow or network-backed caches, parallel downloads and builds, and cache-lock stalls; separate mechanism and fix searches covered Tokio worker blocking, `spawn_blocking`, async filesystem I/O, and cache-lock changes. PR metadata, patches, comments, and linked discussions supplemented search results.

The similar NFS cache-lock regression in astral-sh/uv#18061 and its merged revert astral-sh/uv#18071 concern `EBADF` during exclusive locking, not a stall before locking. The temporary-file PRs astral-sh/uv#20089 and astral-sh/uv#20513 do not change either helper. The blocking-task change in astral-sh/uv#21675 and its revert astral-sh/uv#22051 scoped directory creation to HTTP cache writes, not these locks.
