# `uv venv --clear` and `uv sync` fail with "Directory not empty (os error 39)" when removing a venv on NFS

Issue: astral-sh/uv#23525

Classification: `bug`

## Summary

The reporter observed `ENOTEMPTY` (`Directory not empty (os error 39)`) while replacing a virtual environment on an NFSv3 mount on Linux 6.8 x86_64. Both `uv venv --clear` and `uv sync` were expected to replace the environment, but instead left a partially deleted `.venv`. With uv 0.13.12 and CPython 3.12.16, the package-free `uv venv --clear` case failed 8 of 10 times with 10,000 files in a nested directory, and `uv sync` failed 9 of 18 times when recreating an incompatible project environment containing PyTorch. The reporter also observed the failure on uv 0.10.6, 0.13.10, and the musl build of 0.13.1; no last known-good version was reported.

The reporter says rerunning the command recovers and that no processes held files open or left `.nfs*` placeholders. Independent checks exercised both replacement paths on local ext4 only and did not observe the reported failure.

## Reproduction

**Outcome: `needs_more_information`.** The runner is x86_64 Linux 7.0.0-1018-aws, with ext4 in both writable temporary locations and no NFS mount. A private NFSv3 mount probe returned `Permission denied`. The ext4 controls below establish that the commands reached environment replacement, but do not test the reported filesystem behavior.

- **`uv venv --clear`:** In a temporary directory, ran `uv --offline --no-config venv -q -p 3.12 .venv`, created `.venv/lib/big` with 10,000 empty `header_00001_with_a_longer_file_name.h`-style files, then ran `uv --offline --no-config venv --clear -p 3.12 .venv`. All 10 trials with the public uv 0.13.12 `x86_64-unknown-linux-gnu` binary and managed CPython 3.12.16 exited 0, removed `.venv/lib/big`, and recreated `pyvenv.cfg`. A separate control with the PATH uv 0.13.9 and system CPython 3.12.3 also exited 0 and removed the populated directory.
- **`uv sync`:** In a standalone project with no dependencies, ran `uv --offline --no-config sync --python /usr/bin/python3.12` with `requires-python = ">=3.12,<3.13"` to create `.venv` with CPython 3.12.3. Added 7,065 placeholder headers under `.venv/lib/python3.12/site-packages/torch/include/ATen/ops` without installing PyTorch. After raising `requires-python` to `">=3.12.16,<3.13"`, ran `uv --offline --no-config sync` with uv 0.13.12. It exited 0, reported removing and recreating `.venv`, switched to CPython 3.12.16, and removed the populated directory.
- **Existing coverage:** No NFS/`ENOTEMPTY` replacement test was found under `crates/uv/tests/` or `crates/uv-client/tests/it/`. `create_venv_symlink_clear_preservation` (`crates/uv/tests/python/venv.rs:2319`) verifies successful `--clear` through a symlink without removing the symlink. `sync_python_version` (`crates/uv/tests/sync/sync.rs:11552`) verifies successful replacement when a new Python pin selects a different interpreter. `sync_partial_environment_delete` (`crates/uv/tests/sync/sync.rs:11407`) induces `EACCES` with an unreadable child directory, observes the same removal error on retry, then verifies that sync can recreate the environment after access is restored. It covers recovery, not NFS enumeration or `ENOTEMPTY`.

To validate the report, rerun the package-free `--clear` case in a temporary directory on the affected NFSv3 export. If that export is unavailable, ask for the NFS server implementation and version, its backing filesystem, and the client's mount options so a comparable export can be provisioned. PyTorch and the original project's dependency configuration are not needed for the standalone case.

## Classification

Bug report, pending independent NFS validation: the reported recursive removal failure prevents replacement of a valid virtual environment. The NFS build and wheel cleanup reports concern different cleanup paths. The historical marker-order fix addressed recognition after an interrupted or failed removal, not the underlying removal error; the reporter's successful reruns are consistent with that fix.

## Related

- astral-sh/uv#13986 (closed) — A failed Windows `uv sync` removal left a partial `.venv` that uv refused to recognize on retry. Here the initial failure is NFS `ENOTEMPTY`, and rerunning is reported to work.
- astral-sh/uv#14808 (merged) — Closed astral-sh/uv#13986 by deferring `pyvenv.cfg` deletion. Released in uv 0.8.1, it explains the current recovery behavior but does not retry recursive deletion or prevent the first failure.
- astral-sh/uv#12036 (open) — Reports NFS `ENOTEMPTY`/`EBUSY` in build temporary directories and, in a comment, cleanup of installed wheel `.data` directories. Discussion centers on `.nfs` placeholders; this report concerns whole-environment replacement and reports no such files or open handles.
- astral-sh/uv-dev#1438 (open) — Proposes bounded retries for `ResourceBusy` and `DirectoryNotEmpty` in wheel `.data` cleanup only. The patch touches the wheel installer, not `uv_fs::remove_virtualenv` or build-backend cleanup.

## Supporting evidence

- `crates/uv-virtualenv/src/virtualenv.rs:175` calls `uv_fs::clear_virtualenv` on explicit replacement. For a normal project environment, `uv sync` calls `ProjectEnvironment::get_or_init` (`crates/uv-project-commands/src/sync.rs:215`), whose replacement branch calls the same helper (`crates/uv-environment-operations/src/lib.rs:1138`).
- `crates/uv-fs/src/lib.rs:1057` recursively removes child directories and propagates removal errors before deleting `pyvenv.cfg`. This explains why another invocation can still recognize a partially removed environment after a child removal fails; it does not establish why the child removal failed on NFS.
- The reporter's `getdents64` experiment supports the hypothesis that unlinking between reads can cause a directory listing to miss entries. They report no misses with a single full listing and successful second passes in 20 reruns. This mechanism was not independently verified; test any proposed bounded retry or read-before-delete change on the affected export.

## Search scope

Prior triage searched issues and pull requests for both environment replacement paths, the error strings, and NFS and partial-removal behavior. The closest results are in Related; none documents the same NFS failure during virtual environment replacement.

Ruled out astral-sh/uv#22975 and astral-sh/uv#23090 (same error during Git cache cleanup while a Git child is writing), astral-sh/uv#14815 and astral-sh/uv#14822 (an empty bind-mounted venv root fails with `EBUSY`), and astral-sh/uv#14569 (a superseded proposal to recognize partial environments on later invocations). The PR astral-sh/uv#23381 changes when a moved environment is recreated, not how it is removed. The PR astral-sh/uv-dev#976 centralizes replacement and validates targets but does not retry recursive venv deletion on `ENOTEMPTY`.
