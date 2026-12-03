# `uv venv --clear` and `uv sync` fail with "Directory not empty (os error 39)" when removing a venv on NFS

Issue: astral-sh/uv#23525

Classification: `bug`

## Summary

On Linux 6.8 x86_64 with an NFSv3 mount, replacing an existing virtual environment can abort with `ENOTEMPTY` and leave a partially deleted `.venv`. The package-free `uv venv --clear` reproduction creates 10,000 files in a nested directory; the reporter saw 8 failures in 10 runs on uv 0.13.12. `uv sync` hit the same error in 9 of 18 attempts while recreating an incompatible project environment that contained PyTorch. The package and the `requires-python` change are not prerequisites for the standalone reproduction. The reporter also observed the failure on uv 0.10.6, 0.13.10, and the musl build of 0.13.1.

The earlier Windows fix makes a failed removal recoverable on a subsequent invocation. The NFS build and wheel cleanup reports do not track this virtual environment replacement failure.

## Draft response

Thanks for the standalone reproduction. `uv venv --clear` and `uv sync` use the same cleanup code when replacing a virtual environment, and it currently returns this error without retrying. The change in astral-sh/uv#14808 explains why a rerun can still recognize the partial environment, but it doesn't prevent the first failure. This is separate from the `.nfs` file cleanup in astral-sh/uv#12036. For now, rerun the failed command as in your reproduction. A next step is to test a bounded retry on `ENOTEMPTY` against your NFSv3 reproducer.

## Classification

This is a bug: replacing a valid virtual environment fails during recursive removal and leaves it partially deleted. The NFS build and wheel cleanup reports concern different cleanup paths. The historical marker-order fix addressed recognition after an interrupted or failed removal, not the underlying removal error, and recovery still works in this report. There is no evidence of a regression of that fix, or of an existing issue or PR tracking this NFS virtual environment failure.

## Related

- astral-sh/uv#13986 (closed) — A failed Windows `uv sync` removal left a partial `.venv` that uv refused to recognize on retry. Here the initial failure is NFS `ENOTEMPTY`, and rerunning is reported to work.
- astral-sh/uv#14808 (merged) — Closed astral-sh/uv#13986 by deferring `pyvenv.cfg` deletion. Released in uv 0.8.1, it explains the current recovery behavior but does not retry recursive deletion or prevent the first failure.
- astral-sh/uv#12036 (open) — Reports NFS `ENOTEMPTY`/`EBUSY` in build temporary directories and, in a comment, cleanup of installed wheel `.data` directories. Discussion centers on `.nfs` placeholders; this report concerns whole-environment replacement and reports no such files or open handles.
- astral-sh/uv-dev#1438 (open) — Proposes bounded retries for `ResourceBusy` and `DirectoryNotEmpty` in wheel `.data` cleanup only. The patch touches the wheel installer, not `uv_fs::remove_virtualenv` or build-backend cleanup.

## Supporting evidence

- `crates/uv-virtualenv/src/virtualenv.rs:175` calls `uv_fs::clear_virtualenv` on explicit replacement. For a normal project environment, `uv sync` calls `ProjectEnvironment::get_or_init` (`crates/uv-project-commands/src/sync.rs:215`), whose replacement branch calls the same helper (`crates/uv-environment-operations/src/lib.rs:1138`).
- `crates/uv-fs/src/lib.rs:1057` recursively removes child directories and propagates errors before deleting `pyvenv.cfg`. This confirms the shared failure path and explains why a retry can still identify the environment; it does not establish why the NFS listing missed entries.
- The reporter's `getdents64` experiment supports the hypothesis that deleting one batch before reading the next can cause the server to skip entries. They report no misses with a single full listing and successful second passes in 20 reruns. This has not been independently reproduced. A focused validation would compare a bounded retry or a read-before-delete approach against the package-free reproducer, checking that genuine errors still propagate and that the environment remains recognizable on failure.

## Search scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh`. Searched the two command paths separately: `uv venv --clear`, and `uv sync` recreating an environment after a `requires-python` change. Looked for `Directory not empty`, `os error 39`, `failed to remove directory`, and `ENOTEMPTY`, then for environment replacement and partial deletion without package, version, or platform constraints. Cause- and fix-oriented terms included NFS, `getdents64`, `remove_virtualenv`, `remove_dir_all`, `pyvenv.cfg`, and cleanup retry. PR text search did not surface known matches, so review also used state listings, issue timelines, direct PR inspection, and release notes.

Ruled out astral-sh/uv#22975 and astral-sh/uv#23090 (same error during Git cache cleanup while a Git child is writing), astral-sh/uv#14815 and astral-sh/uv#14822 (an empty bind-mounted venv root fails with `EBUSY`), and astral-sh/uv#14569 (a superseded proposal to recognize partial environments on later invocations). The PR astral-sh/uv#23381 changes when a moved environment is recreated, not how it is removed. The PR astral-sh/uv-dev#976 centralizes replacement and validates targets but does not retry recursive venv deletion on `ENOTEMPTY`.
