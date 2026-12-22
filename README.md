# Hardlink-limit recovery on Windows/NTFS after uv 0.14.0

**Issue** astral-sh/uv#24191

## Summary

On Windows Server 2019 Standard (10.0.17763, x86_64, NTFS), the reporter starts with an empty cache and installs 1,100 distinct local wheels in batches of 100. Each wheel contains the same 64 KiB file under its `.data/data/share` directory. Each batch uses a fresh virtual environment that is removed after a successful install. The reporter's CI cache is used by one job at a time.

| uv and link mode | Reported result |
| --- | --- |
| 0.13.17, Windows default hardlink | All 1,100 wheels install. Each cached wheel has a separate payload. |
| 0.14.0, Windows default hardlink | Batch 10 fails with `failed to rename file … (os error 5)` while replacing an `archive-v0` payload. The shared file has about 1,021 links around the failure. |
| 0.14.0, `UV_LINK_MODE=copy` | All 1,100 wheels install. The reporter counts 78 distinct cached payloads after the shared file hits NTFS's hardlink limit. |

The affected build is uv 0.14.0 (`5fa93ac02`, `x86_64-pc-windows-msvc`). The report omits the Python version.

## Classification

Bug report for a Windows installer regression after the content-addressed cache became the default. The Linux runs confirm the change in cache sharing and exercise successful recovery at link exhaustion. The cause of the denied rename on Windows remains open.

## Reproduction

**Outcome** `not_reproducible` on the available Linux runner. Native Windows Server 2019 and NTFS were unavailable.

### Setup and commands

The independent fixture creates 1,100 dependency-free wheels with unique names and the same deterministic 64 KiB `blob.bin` under each wheel's `.data/data/share/<package>/` directory. Each case starts with an empty cache. Commands run offline with configuration discovery disabled. The cache and virtual environments share one ext4 filesystem on Linux x86_64, kernel 7.0.0-1020-azure, with CPython 3.12.3. The comparison uses the official Linux binaries for 0.13.17 and 0.14.0. The installed uv 0.13.12 on PATH also ran the baseline.

Each batch used these commands, with `packages` holding 100 consecutive names such as `exp0000` through `exp0099`. The fixture checked every installed payload and deleted the fresh environment before the next batch. Hardlink mode was explicit because 0.14.0 defaults to clone on Linux and hardlink on Windows.

```bash
uv --no-config --offline --cache-dir "$cache" venv -q --python /usr/bin/python3.12 "$venv"
uv --no-config --offline --cache-dir "$cache" pip install -v \
  --python "$venv/bin/python" --no-index --find-links "$wheels" \
  --link-mode hardlink "${packages[@]}"
```

### Observed results

| Case | Result on ext4 |
| --- | --- |
| 0.13.12 and 0.13.17, hardlink | All 11 batches installed. Each version had 1,100 distinct cached payload inodes. |
| 0.13.17, hardlink with `--preview-features content-addressed-cache` | All 11 batches installed. The 1,100 cached payload paths shared one inode. |
| 0.14.0, hardlink | All 11 batches installed. The 1,100 cached payload paths shared one inode, with 1,201 links while the last environment existed. |
| 0.14.0, copy | All 11 batches installed. The 1,100 cached payload paths shared one inode, with 1,101 links including the shared cache object. |
| 0.14.0, hardlink near the ext4 limit | All 11 batches installed. Batches 10 and 11 logged `Hit link limit` for shared `archive-v0` payloads and completed without rename errors. |
| 0.14.0, copy near the ext4 limit | All 11 batches installed. The shared object reached 65,000 links in batch 11 and the 1,100 cached payloads ended up on 78 distinct inodes. |

For the two limit cases, the fixture added temporary hardlinks outside the cache after batch 9 until ext4 returned `EMLINK` at 65,000 links. It then removed 123 temporary links, the same headroom that 901 links leave under NTFS's 1,024-link limit at that point in the reported workload.

Fixture and logs are in the temporary directory `uv-24191.EaocWW`. See `repro.py`, `capped-hardlink/batch10.log` and `capped-copy/batch11.log`.

### Existing coverage and implementation

- `crates/uv/tests/pip/pip_sync.rs`, `install_hardlink_after_emlink`, primes the cache with `iniconfig==2.0.0`, adds external links to one cached `.py` file until it gets `TooManyLinks`, and runs `uv pip sync --link-mode hardlink` in a second environment on the same filesystem. It asserts that the install succeeds and that another hardlink can be created from the cached path afterward. The 0.14.0 workflow sets `UV_INTERNAL__TEST_LOWLINKS_FS` to an NTFS directory on Windows Server 2022 and also runs the test on ext4 on Linux. The test covers recovery for one saturated cached file during a reinstall. The issue uses shared data from hundreds of distinct wheels on Windows Server 2019.
- In 0.14.0, `try_hardlink_file` in `crates/uv-fs/src/link.rs` handles `TooManyLinks` by copying the cached source to a temporary file and hardlinking that copy at the install destination. The destination already has the payload when uv attempts to rename the temporary file over the cached source. The helper returns a rename error to the caller, and a permission error after hardlink mode is established can abort the install. That sequence matches the paths in the Windows error. Whether a concurrent wheel install held the shared file open remains unverified. [Recovery code](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-fs/src/link.rs#L775-L799) and [caller error handling](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-fs/src/link.rs#L638-L690)
- Copy mode skips environment hardlinks. Cache publication still tries to share identical files. `persist_archive_file` in `crates/uv-distribution/src/distribution_database.rs` copies the payload if the link into an unpublished archive fails. The 64 KiB fixture payload exceeds the 1 KiB threshold for file-level sharing.

A native rerun needs Windows Server 2019 build 17763 with the cache and environments on the same NTFS volume. Capture the Python version, any concurrency settings, and verbose output from the first failed batch. The `Hit link limit` diagnostic immediately before a rename failure would identify the installer recovery path.

## Proposed fix

A contributor proposed treating the cache replacement as best-effort once the fresh copy is linked at the install destination. If that rename fails, the destination can keep the fresh copy and the cache can keep serving the original file. A later install may need to repeat recovery if the original file is still at the link limit. The contributor reports having a patch and a unit test that injects a rename error. The patch and test results remain unverified. The proposal is awaiting maintainer review. [Contributor comment](https://github.com/astral-sh/uv/issues/24191#issuecomment-7969261820)

## Related

- astral-sh/uv#17699 added installer hardlink-limit recovery in uv 0.10.9 after AWS EFS installs hit the link limit.
- astral-sh/uv#21327 introduced cross-wheel file sharing. astral-sh/uv#23819 made the content-addressed cache the default in 0.14.0.
- astral-sh/uv#23852 moved the Linux recovery test from Minix to ext4 because Minix cannot store the digest filenames.
- astral-sh/uv#24029 excluded files smaller than 1 KiB from file-level sharing.
- astral-sh/uv#17679 and its retry proposals astral-sh/uv#21489 and astral-sh/uv#21522 concern renaming an entire wheel archive during cache publication. astral-sh/uv#2810 concerns simultaneous uv processes sharing one cache. astral-sh/uv#24127 handles a cold-cache directory rename on WSL1.
