# Hardlink limit recovery fails on Windows/NTFS: "failed to rename file … (os error 5)" since content-addressed cache (0.14.0)

**Issue** astral-sh/uv#24191

**Classification** `bug`

## Summary

On Windows Server 2019 with NTFS, `uv pip install` reports `failed to rename file … (os error 5)` while replacing a cached wheel’s `.data` payload. The reporter starts with an empty cache and installs 1,100 distinct wheels, each containing the same 64 KiB data file, in batches of 100. Each batch uses a fresh virtual environment that is deleted after a successful install. The CI cache is used by one job at a time.

| uv version and link mode | Reported outcome |
| --- | --- |
| 0.13.17, default hardlink | All 1,100 wheels install. Each cached wheel has a separate copy of the payload. |
| 0.14.0, default hardlink | The tenth batch fails. The reporter observes about 1,021 links on the shared file around the failure. |
| 0.14.0, `UV_LINK_MODE=copy` | All 1,100 wheels install. Cache entries begin using separate copies once the shared object reaches the NTFS link limit. |

The closest PRs cover the original link-limit recovery, the 0.14.0 cache rollout, the existing recovery test, and the small-file sharing cutoff. No existing issue or PR was found that tracks the NTFS recovery rename failure.

## Draft response

The rename in your log matches the installer’s recovery path when a cached file hits its hardlink limit. In 0.14.0, different wheels can share the same cached file, and hardlink installs use more links on that file. The existing Windows CI test saturates one cached file before reinstalling a single wheel. The next step is to run your batch of wheels on Windows Server 2019 and determine why NTFS denies the replacement. `UV_LINK_MODE=copy` is the workaround you verified for the affected runners.

## Classification

The reported workload succeeds with the default link mode in 0.13.17 and aborts in 0.14.0 when a shared file approaches the NTFS link limit. Copy mode succeeds in 0.14.0. The tagged source confirms that the installer is intended to recover from link exhaustion and that its recovery performs the reported kind of rename. This is a regression in the default install path after cross-wheel sharing became the default. The Windows reproduction and the proposed open-handle race remain unverified.

## Related

- astral-sh/uv#17699 — Handle the hard link limit gracefully instead of failing (merged). Shipped in uv 0.10.9 after installs hit the link limit on AWS EFS. It added the TooManyLinks recovery that copies the cached source, hardlinks the copy into the environment, and renames the copy over the cached path. That last operation matches the rename reported on NTFS.
- astral-sh/uv#23819 — Stabilize the content-addressed cache (merged). Enabled content-addressed caching by default in 0.14.0. The file-level sharing introduced in astral-sh/uv#21327 lets different wheel archives hardlink the same payload, so those archives and their hardlink installs consume the same file’s link budget.
- astral-sh/uv#23852 — Use ext4 for the hardlink limit test on Linux (merged). Moved the Linux test from Minix to ext4 because Minix could not store the cache’s digest filenames. The 0.14.0 Windows workflow also configures NTFS for this test, which fills one cached file’s link count before reinstalling a single wheel. The reported workload builds up links across hundreds of distinct cached wheels.
- astral-sh/uv#24029 — Skip file-level deduplication for wheel files smaller than 1 KiB (merged). Reduced pressure on the filesystem link limit by excluding files smaller than 1 KiB from file-level sharing. The 0.14.0 source includes that guard, and the reproduction’s 64 KiB payload is still eligible for sharing.

## Supporting evidence

- In 0.14.0, `persist_archive_file` tries to link the shared object into the unpublished wheel archive and copies the object if the link fails. `UV_LINK_MODE=copy` bypasses environment hardlinking while archive publication can still share files. This explains why copy mode can retain cache deduplication until the shared object fills up. [Cache publication](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution/src/distribution_database.rs#L1784-L1802)
- `try_hardlink_file` handles `TooManyLinks` by making a temporary copy beside the cached source, linking the copy into the environment, and calling `fs_err::rename` over the source. In a wheel that has already successfully hardlinked a file, the 0.14.0 linker propagates a permission error from this path. The report’s source and target are both inside the cached wheel, which is consistent with this recovery branch. The concurrency discussion in astral-sh/uv#17699 concerned multiple processes replacing a cached file. The reason for the denied rename on Windows Server 2019 is still open. [Hardlink recovery](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-fs/src/link.rs#L775-L799) and [installer error handling](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-fs/src/link.rs#L638-L698)
- `install_hardlink_after_emlink` explicitly passes `--link-mode hardlink`, saturates one cached `.py` file with external links and then installs into a fresh environment. The release workflow points this test at `C:\uv` on Windows Server 2022 and at ext4 on Linux. The new report exercises batches of different wheels sharing a data payload on Windows Server 2019. [Integration test](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/tests/pip/pip_sync.rs#L291-L375) and [Windows CI](https://github.com/astral-sh/uv/blob/0.14.0/.github/workflows/test.yml#L242-L305)

## Search scope

Searched open and closed uv issues and open, closed, and merged PRs for the literal rename error, os error 5, ERROR_ACCESS_DENIED, archive-v0, NTFS, the 1,024-link threshold, and UV_LINK_MODE=copy. Searched separately for Windows cache permission failures, file sharing across wheels, hardlink exhaustion, TooManyLinks, EMLINK, and prior recovery changes. PR keyword results omitted known PRs, so I also checked open PRs, release-window PR listings, merged commit history, and linked discussions. The rename in astral-sh/uv#17679 publishes an entire wheel archive, and its retry proposals in astral-sh/uv#21489 and astral-sh/uv#21522 target that failure. In astral-sh/uv#2810, simultaneous uv processes share one cache. The fix in astral-sh/uv#24127 handles a cold-cache directory rename on WSL1. Here, the failure occurs during replacement of a cached file at link exhaustion.

## Follow-up

Run the supplied batches on Windows Server 2019 with debug logging around the first failed install. The `Hit link limit` message and the following rename error can confirm the failing branch. A single-wheel install against a pre-saturated shared payload would show whether the failure also occurs outside the batch. Continue using `UV_LINK_MODE=copy` on affected runners while investigating.
