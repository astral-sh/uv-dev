# macOS: uv pip install time jumps when wheel files reach 1 KiB

**Issue** astral-sh/uv#24221

**Classification** bug

## Summary

The report compares offline `uv pip install` runs for two local wheels with 1,024 distinct, uncompressed payloads each. Every run used a fresh virtual environment and an empty persistent cache. Increasing each payload from 1,023 to 1,024 bytes changed the number of hardlinks between `archive-v0` and `files-v0` from zero to 1,024.

The reporter measured a median increase from 224.6 to 491.1 ms on an M5 Pro running macOS 26.5.1, uv 0.14.0 (`5fa93ac02`), and CPython 3.13.15. An M1 running macOS 15.7.7, uv at `26bb5c78b`, and CPython 3.13.9 went from 85.6 to 279.2 ms. On the M1, a local build that raised the macOS cutoff to 4 KiB (`845420c75`) moved the reported jump to the 4,095-to-4,096-byte boundary. Separate verbose runs on the M5 Pro showed the largest increase in `Prepared` time.

## Classification

Reported cold-cache performance issue. The 1 KiB eligibility rule is intentional. The reporter asks whether the cost on macOS warrants a platform-specific cutoff. On the M1, the 4 KiB build reportedly improved fresh Jupyter and SciPy plus Polars installs and slowed cached Django installs. One replay of 303 wheel archives retained 91.7% of the sharing savings at a cost of 15.4 MiB in additional allocated blocks. Background activity and a noisy M5 Pro control limit what those package-level comparisons establish.

## Reproduction

**Outcome** `not_reproducible` on the available Linux runner. The 1 KiB hardlink transition and a smaller timing increase were observed. The more-than-twofold slowdown reported on macOS remains unverified.

Rebuilt two stored ZIP wheels named `fileprobe-1.0-py3-none-any.whl` with valid wheel metadata and RECORD entries. Each had 1,024 regular payloads in 32 directories. Each payload contained a distinct four-byte index followed by zero padding to 1,023 or 1,024 bytes. Ran the commands below in a separate temporary directory for each sample with a clean subprocess environment and the wheel path set to the selected fixture. The timed install always started with an empty `cache` directory or no directory at that path.

```sh
uv venv --no-config --quiet --offline --no-cache --no-python-downloads \
  --python "$PYTHON" env
uv pip install --no-config --no-python-downloads --python env/bin/python \
  --cache-dir cache --offline --no-deps --no-index "$WHEEL"
```

The runner was x86_64 Linux 7.0.0-1020-azure with ext4 temporary storage. All measurements used CPython 3.13.15. The baseline was the installed uv 0.13.12 on PATH. The uv 0.14.0 Linux release and Python were installed into temporary storage. Each configuration had eight measured pairs in alternating order after one discarded warmup pair. Timings are subprocess wall times and exclude environment setup and validation. The OS page cache was left intact. Validation checked every archived and installed payload against its original bytes and matched archive and file-store objects by device and inode.

| Configuration | Median at 1,023 B | Median at 1,024 B | Slower at 1,024 B | Archive-to-store hardlinks |
| --- | ---: | ---: | ---: | ---: |
| uv 0.14.0 defaults | 86.84 ms | 91.65 ms | 7/8 | 0 → 1,024 |
| uv 0.14.0 with `--link-mode copy` | 117.08 ms | 135.29 ms | 7/8 | 0 → 1,024 |
| uv 0.13.12 defaults | 88.25 ms | 88.22 ms | 4/8 | 0 → 0 |
| uv 0.13.12 with `--preview-features content-addressed-cache` | 95.19 ms | 93.80 ms | 3/8 | 1,024 → 1,024 |

With uv 0.14.0 defaults, median `Prepared` time rose from 8.5 to 14.5 ms and median `Installed` time was 6 ms at both sizes. The 1,024-byte runs created 1,024 file-store objects across 251 shard directories. The copy-mode control confirmed that cache hardlinks still appeared when files were copied into the environment. The Linux harness and individual timings are in `uv-24221.gdMw8KD7/probe.py`, `uv-24221.gdMw8KD7/samples.json`, and `uv-24221.gdMw8KD7/samples-copy.json` beside this README.

In `crates/uv/tests/build/cache.rs`, `only_payload_files_use_archive_file_store_local_serial` and `only_payload_files_use_archive_file_store_local_concurrent` install a local wheel with payloads on either side of the cutoff. They snapshot the file-store objects, verify by file identity that the 1,023-byte `module.py` remains private and the eligible 1,024-byte payloads share objects, and check the installed module bytes. These tests cover file-store eligibility. They make no timing assertions.

Independent verification of the timing needs an Apple Silicon Mac running stock uv 0.14.0 and CPython 3.13.15 with the same paired, fresh-cache fixture. Record the filesystem for the temporary cache and environment. The Linux results cannot establish the macOS slowdown or how much of it comes from directory creation, hardlinking, or other preparation work.

## macOS profiling and benchmarks

The reporter kept the 1,024-byte wheel fixed and varied `UV_CONCURRENT_INSTALLS`. At default concurrency, 54% and 39% of uv's on-CPU samples in two runs showed spinning on a lock in the macOS sandbox's hardlink check. With one worker, the spin path appeared in 1 of 6,048 samples and 0 of 4,998 samples. The link check itself still appeared in about 54% of samples, and all 1,024 cache hardlinks were present. [Reporter’s profiling comment](https://github.com/astral-sh/uv/issues/24221#issuecomment-8094791501)

The uv 0.14.0 source confirms that `UV_CONCURRENT_INSTALLS` sizes the shared Rayon pool, which also runs file-store publication workers. In the reporter's unprofiled M5 Pro runs at 1,024 bytes, setting `UV_CONCURRENT_INSTALLS=1` reduced median aggregate CPU time from 4,706.8 to 457.0 ms. Median wall time went from 486.5 to 490.6 ms, and one worker was faster in 6 of 12 pairs. Because the setting also affects other stages, the wall-time comparison measures the effect of changing the whole pool. [Pool configuration](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/src/lib.rs#L552) · [File-store publication](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution/src/distribution_database.rs#L1722) · [Reporter’s one-worker benchmark](https://github.com/astral-sh/uv/issues/24221#issuecomment-8094791501)

In a separate experiment, the reporter used a local uv 0.14.0 build that capped wheel extraction and file-store publication at four workers while keeping installation into the environment at default concurrency. Against the same build with the cap off, the median paired wall-time reduction for the 1 KiB reproducer was 28.0% on an M1 and 66.5% on an M4 Pro. Across seven real-package workloads, reductions ranged from 0.9% to 23.6% on the M1 and 32.6% to 60.8% on the M4 Pro. Each workload had six offline pairs per machine with fresh environments and empty caches, and CPU time fell in all 96 cold pairs. Warm-cache results for real packages showed inconsistent gains, and separate M5 Pro runs under variable load produced mixed wall times, including regressions. [Reporter’s four-worker benchmark](https://github.com/astral-sh/uv/issues/24221#issuecomment-8116828565)

The four-worker cap is a candidate optimization for cold preparation. Comparing extraction and publication caps independently would help identify where the wall-time gain comes from. Use both fixture sizes and representative real wheels on a quiet Mac, include warm-cache controls, and record CPU time, wall time, preparation and installation timings, and cache hardlink counts.

## Related

- astral-sh/uv#24029 (merged) introduced the 1 KiB cutoff shipped in uv 0.14.0. In the earlier cache sample, it retained 98.6% of the deduplication savings with 29% fewer hardlinks. The cutoff was shared across platforms.
- astral-sh/uv#21327 (merged) introduced per-file sharing between `archive-v0` and `files-v0`. Its Linux/ext4 benchmark comment measured about 3–4% cold-install overhead for selected wheels against a binary-only cache.
- astral-sh/uv#24049 (open) reduces shard-directory creation and removal for temporary caches under `--no-cache`. The report uses an empty persistent `--cache-dir` for each install.
- astral-sh/uv#24022 (open) uses cached payloads to skip writes while unpacking local wheels. It skips lookups when the file store is absent. The reported fresh-cache runs publish new objects.
- astral-sh/uv#23819 (merged) enabled the content-addressed cache by default in uv 0.14.0. The release notes explain that existing cache entries are reused and newly cached wheels are deduplicated.
- astral-sh/uv#19694 (closed) was the earlier binary-payload prototype. It documented the cold-install cost of sharing every file and provided the cache-size sample used to choose 1 KiB in astral-sh/uv#24029.

## Supporting evidence

In uv 0.14.0, `persist_archive_files` selects eligible payloads of at least 1,024 bytes, groups target paths by file-store shard directory, and creates each directory before workers publish its objects. For a new object, it first tries to hardlink the extracted file into the store. Smaller payloads still contribute to the archive hash and remain in the unpacked wheel. [uv 0.14.0 source](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution/src/distribution_database.rs#L1722)

At checkout commit `26bb5c78b`, `shared_file_path` applies the same cutoff after the refactor in astral-sh/uv#24106. [Checkout source](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-distribution/src/extracted_wheel.rs#L158)

## Search scope

The earlier issue-context search covered open and closed issues and pull requests for both thresholds, cold wheel preparation, file-level deduplication, and cache shards. It found no earlier report of this macOS slowdown with an empty persistent cache. Nearby reports covered a WSL1 rename failure in astral-sh/uv#24127, copying into a macOS environment in astral-sh/uv#24121, and an NTFS link-count failure and fix in astral-sh/uv#24191 and astral-sh/uv#24201.
