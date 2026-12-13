# `uv-fs`: `persist_with_retry` and Windows `rename_with_retry` wrap blocking `fs_err::rename` in async blocks

Issue: astral-sh/uv#23746

Classification: `bug`

## Summary

Two async helpers run synchronous renames on the thread polling the future: `persist_with_retry`
on non-Windows and each attempt of `rename_with_retry` on Windows. The report proposes offloading
both, as non-Windows `rename_with_retry` already does. Temporary-file creation, cache lock setup,
and earlier Windows rename retries are related, but none tracks offloading these two rename calls.

## Draft response

Thanks for pointing this out. Both rename calls run synchronously on the thread polling the
future. On Windows, the backoff sleep yields, but each rename attempt does not. The next step is
to offload both calls while keeping the Windows `PermissionDenied` retries and ensuring the
temporary file stays alive until the rename finishes, even if the caller is cancelled.

## Classification

This is a `bug` because potentially blocking filesystem work runs inline on Tokio workers in
both existing async paths. The source establishes the scheduling problem without a reproduction;
the report does not establish how often it causes user-visible stalls or name an affected release
or failing command. It is not a duplicate or a demonstrated regression of the earlier retry
fixes, which addressed transient rename failures rather than where the rename runs.

## Source Evidence

The report links to commit `ef6938584465a296df0ea5bd901147747e274411`, which matches the checkout.

- At `crates/uv-fs/src/lib.rs:795`, non-Windows `persist_with_retry` awaits an async block with
  no suspension point around `fs_err::rename`. `write_atomic` calls this helper at
  `crates/uv-fs/src/lib.rs:498`; `crates/uv-client/src/cached_client.rs:494` uses that atomic
  write to store HTTP cache entries.
- At `crates/uv-fs/src/lib.rs:617`, Windows `rename_with_retry` calls synchronous `fs_err::rename`
  on every attempt. The backoff uses `tokio::time::sleep` and retries `PermissionDenied` at
  `crates/uv-fs/src/lib.rs:621`. Non-Windows already uses `fs_err::tokio::rename` at
  `crates/uv-fs/src/lib.rs:635`. Cache archive persistence awaits this helper at
  `crates/uv-cache/src/lib.rs:420` and `crates/uv-cache/src/lib.rs:442`.
- The proposed offload should retain the current retry predicate and backoff. For the owned
  `NamedTempFile` in `persist_with_retry`, verify that cancellation does not drop the temporary
  file before a queued rename can use it. The separate Windows `NamedTempFile::persist` retry
  path and the sync helpers are outside the two reported call sites.

## Related

- astral-sh/uv#19429 (open issue): Tracks blocking creation of temporary files from async code,
  including `uv-fs` callers. It covers opening the file, not renaming it into place.
- astral-sh/uv#20089 (open PR): Offloads temporary-file creation in `write_atomic` but explicitly
  leaves its `persist_with_retry` step unchanged.
- astral-sh/uv#23747 (open issue): Reports the same kind of Tokio worker blocking during cache
  work, but from `create_dir_all` before acquiring cache locks, not from rename or persistence.
- astral-sh/uv#10026 (merged PR): Introduced async `persist_with_retry` for atomic writes and the
  inline non-Windows `fs_err::rename` branch. Its objective was retrying Windows file-lock
  failures, not offloading the rename.
- astral-sh/uv#2419 (merged PR): Introduced `rename_with_retry` for cache moves, with synchronous
  rename attempts on Windows and Tokio rename elsewhere. It addresses transient Windows
  `PermissionDenied` errors, not worker blocking.

## Search Scope

Searched open and closed issues and open, closed, and merged PRs using the two helper names,
`fs_err::rename`, and `fs_err::tokio::rename`. Separately searched for cache hangs under concurrency
and slow filesystems, and for blocking filesystem work, Tokio workers, `spawn_blocking`, atomic
persists, and retry fixes. Checked PR diffs, linked discussions, and `uv-fs` history.

The tempfile PR astral-sh/uv#20513 changes the signature of `persist_with_retry` but still addresses
creation rather than offloading rename. The build hang in astral-sh/uv#22348 and its proposed fix
astral-sh/uv#22465 concern lock waiters exhausting Tokio's blocking pool, not inline renames on
async workers. The Windows retry fix astral-sh/uv#11008 restores the temporary file between
attempts; astral-sh/uv#21489 proposes broader request retries for `PermissionDenied`. Neither
offloads these calls. The wheel-cache discussion astral-sh/uv#16841 mentions `rename_with_retry`,
but concerns missing or damaged cache contents rather than scheduling.
