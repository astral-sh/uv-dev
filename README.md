# macOS: uv pip install time jumps when wheel files reach 1 KiB

**Issue** astral-sh/uv#24221

**Classification** bug

## Summary

The report compares offline `uv pip install` runs for a local synthetic wheel with 1,024 distinct, uncompressed payload files. Each run has a fresh virtual environment and an empty persistent `--cache-dir`, with warm OS pages. At 1,023 bytes per file, none of the 1,024 payloads shared an inode between `archive-v0` and `files-v0`. At 1,024 bytes per file, all 1,024 did.

The reported median went from 224.6 to 491.1 ms on an M5 Pro running uv 0.14.0, and from 85.6 to 279.2 ms on an M1 running `26bb5c78b`. On the M1, a local build changing the macOS cutoff to 4 KiB moved the reported jump to the 4,095-to-4,096-byte boundary. Separate verbose runs on the M5 Pro put most of the difference in `Prepared`.

The proposed 4 KiB cutoff also helped fresh Jupyter and SciPy + Polars installs on the M1, while cached Django was slower. The reporter measured 91.7% of the sharing savings retained in one replay of 303 wheel archives, with 15.4 MiB more allocated file blocks. Background activity and noisy M5 Pro controls limit how broadly to apply those package-level numbers.

astral-sh/uv#24029 set the 1 KiB cutoff, and astral-sh/uv#23819 enabled the content-addressed cache by default in uv 0.14.0. Open PRs cover cache hits and temporary caches. No existing discussion was found for the reported macOS slowdown with a fresh persistent cache.

## Draft response

uv 0.14.0 starts sharing eligible wheel files at 1 KiB. On an empty cache, crossing that threshold can create file-store directories and add a hardlink for each new object. astral-sh/uv#24029 chose that cutoff to retain most of the space savings while reducing hardlink counts. The earlier benchmarks ran on Linux/ext4, and astral-sh/uv#24022 saves writes when the file is already cached.

Your measurements show the jump moving with the cutoff. The next step is to profile wheel preparation on macOS to separate directory creation from linking, then retest 1 KiB and 4 KiB on a quiet Mac with representative fresh installs, cached installs, and upgrades. Measuring disk usage alongside install time will help decide whether to change the cutoff.

## Classification

The reported one-byte change more than doubles cold local-wheel install time on two Macs. The release source confirms that the change crosses the threshold for publishing new objects to the default cache. The threshold is intentional, and the measured slowdown is a performance problem in an existing install path. A macOS-specific cutoff is a proposed mitigation. The related work covers the original design and different cache scenarios, with no prior fix for this slowdown identified.

## Related

- astral-sh/uv#24029 (merged) — Skip file-level deduplication for wheel files smaller than 1 KiB. Introduced the exact 1 KiB cutoff shipped in uv 0.14.0. In the earlier cache sample, it retained 98.6% of the deduplication savings with 29% fewer hardlinks. The cutoff was shared across platforms.
- astral-sh/uv#21327 (merged) — Deduplicate all files in the wheel cache. Introduced per-file sharing between `archive-v0` and `files-v0`. Its benchmark comment measured about 3–4% cold-install overhead for selected wheels on Linux/ext4 against a binary-only cache. The new report isolates the per-file threshold on macOS.
- astral-sh/uv#24049 (open) — Use fewer file store directories for `--no-cache` installs. Targets directory creation and removal in the same file store by reducing the number of shards for temporary caches. The reported command creates a fresh persistent cache with `--cache-dir`.
- astral-sh/uv#24022 (open) — Link small cached payloads while unpacking seekable wheels. Uses the same local-wheel path and 1 KiB floor to skip writes on file-store hits. It skips lookups when the file store is absent, so the empty-cache reproduction still pays to publish new objects.
- astral-sh/uv#23819 (merged) — Stabilize the content-addressed cache. Enabled content-addressed caching by default in uv 0.14.0. It explains why a standard install of a new wheel exercises file sharing without a preview flag.
- astral-sh/uv#19694 (closed) — Deduplicate binary payloads in the wheel cache. The superseded prototype documented the cold-install cost of sharing every file and provided the cache-size sample used to choose 1 KiB in astral-sh/uv#24029. Its benchmarks compared file selection policies in the earlier implementation.

## Supporting evidence

In uv 0.14.0, `persist_archive_files` selects eligible payloads of at least 1,024 bytes, groups their target paths by file-store directory, and creates those directories before its workers publish the objects. For a new object it first tries to hardlink the extracted file into the store. Smaller payloads still contribute to the archive hash and remain in the unpacked wheel. [uv 0.14.0 source](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution/src/distribution_database.rs#L1722)

The checkout at `26bb5c78b` expresses the same cutoff in `shared_file_path` after the refactor in astral-sh/uv#24106. The source establishes why the one-byte change switches the cache work on. The available macOS timings measure the full preparation path, so attributing the elapsed time among directory creation, hardlink calls, and other cache work requires profiling. The measurements above are from the report. [Checkout source](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-distribution/src/extracted_wheel.rs#L158)

## Search scope

Authenticated `gh` searches covered open and closed issues and open, closed, and merged pull requests. Literal searches used the 1 KiB and 4 KiB sizes, 1,023/1,024 bytes, `fileprobe`, `archive-v0`, `files-v0`, and `MIN_FILE_SIZE`. Symptom searches looked for slow wheel installs and cold-cache preparation without package or platform filters. Fix-oriented searches covered file-level deduplication, hardlink cutoffs, cache shards, and the uv 0.14.0 rollout. PR listings, comments, and cross-references supplemented the search index. Ruled out astral-sh/uv#24127, which fixes a WSL1 rename failure in the same cold-cache path, astral-sh/uv#24121, which optimizes copying into an environment on macOS, and astral-sh/uv#24191 and astral-sh/uv#24201, which concern an NTFS link-count failure and its fix.
