# `uv-fs`: `persist_with_retry` and Windows `rename_with_retry` wrap blocking `fs_err::rename` in async blocks

Issue: astral-sh/uv#23746

Classification: `bug`

## Summary

The report identifies two async paths that wrap synchronous `fs_err::rename` calls:
`persist_with_retry` on non-Windows and each attempt of `rename_with_retry` on Windows. It
proposes offloading both, as non-Windows `rename_with_retry` already does. A Linux CLI trace
confirms that the HTTP cache rename runs on the Tokio executor thread and stalls that thread
when delayed. The Windows path was inspected but not exercised.

Maintainer zanieb recommends fixing the runtime blocking. The discussion does not establish an
assignee or timeline.

## Classification

This is a source-confirmed scheduling bug, not a reported install failure or a demonstrated
regression. The reporter clarified that static analysis flagged a potential performance problem;
they did not observe a stall in actual use. They suspect the impact would be most noticeable on
Windows in the presence of antivirus file locking or network delays, but supplied no Windows
reproduction or benchmark.

The controlled Linux experiment confirms that a slow rename stalls the executor, not how often
or how severely this happens on real filesystems. Earlier retry fixes address transient rename
failures rather than which thread executes the rename.

## Reproduction

**Outcome: `reproducible` on Linux for `persist_with_retry`.** Tested the installed uv 0.13.12
from `PATH` on Ubuntu 24.04 x86-64 (ext4), with CPython 3.12.3 and strace 6.8. The linked
checkout declares uv 0.13.15 and was not built. No project, workspace, build backend, or
external index was needed.

In a temporary directory, serve a loopback simple index at `http://127.0.0.1:<port>/simple/`.
The fixture uses Python's `SimpleHTTPRequestHandler` with `Cache-Control: public, max-age=3600`.
Serve `simple/rename-probe/index.html` with a relative link to
`rename_probe-1.0.0-py3-none-any.whl` in the same directory. The test wheel is a ZIP with an
empty `rename_probe.py` and `rename_probe-1.0.0.dist-info/{METADATA,WHEEL,RECORD}`: distribution
`rename-probe`, version `1.0.0`, no dependencies, tag `py3-none-any`. The local fixture and
per-thread traces are in `$RUNNER_TEMP/uv-rename-repro.TL54nR`.

Run with the fixture server already listening, `index_url` set to its simple index URL, and
the current directory set to the temporary work directory:

```bash
uv_bin=$(command -v uv)
mkdir -p home tmp
run_uv() {
    local run=$1; shift
    env -i PATH=/usr/bin:/bin HOME="$PWD/home" TMPDIR="$PWD/tmp" \
        strace -ff -tt -T -s 300 -o "$run.trace" \
        -e trace=prctl,epoll_wait,epoll_pwait,rename,renameat,renameat2 "$@" -- \
        "$uv_bin" --no-config --no-python-downloads --cache-dir "$PWD/$run-cache" \
        pip install --python /usr/bin/python3 --target "$PWD/$run-site" \
        --default-index "$index_url" rename-probe==1.0.0
}
run_uv control
run_uv probe -e inject=rename:delay_enter=500ms:when=2
```

- Both cold-cache runs installed the wheel successfully. The baseline cache-entry `rename`
  into `simple-v28/index/.../rename-probe.rkyv` took about 11 µs on `main2`, the same thread
  issuing the executor's `epoll_wait` calls.
- On this fixture and uv version, the second plain `rename` on `main2` is that cache write.
  With the delay injected, the trace shows it took 500 ms and `main2` did not resume polling
  until it returned. uv reported 7 ms resolving without the delay and 506 ms with it. This
  is a controlled delay, not a measurement of normal filesystem performance.
- The wheel archive `rename` into `archive-v0/` ran on a separate `tokio-rt-worker` thread in
  both runs, consistent with the non-Windows `rename_with_retry` offload.
- Windows `rename_with_retry` remains unverified at runtime. A Windows run of the same
  cold-cache wheel install, tracing the archive rename and executor thread, would check it.

Existing coverage: `revalidation_updates_only_policy` in
`crates/uv-client/tests/it/cached_client.rs:180` primes the HTTP cache, then checks that a 304
updates cache policy in place and that subsequent reads use it. It does not check which thread
runs the initial rename or whether the executor keeps polling during it.

## Source Evidence

The report links to commit `ef6938584465a296df0ea5bd901147747e274411`, which matches the checkout.

- At `crates/uv-fs/src/lib.rs:795`, non-Windows `persist_with_retry` awaits an async block with
  no suspension point around `fs_err::rename`. `write_atomic` calls this helper at
  `crates/uv-fs/src/lib.rs:498`; `crates/uv-client/src/cached_client.rs:494` uses that atomic
  write to store HTTP cache entries. `crates/uv/src/lib.rs:3119` builds a current-thread Tokio
  runtime that runs on `main2` (`crates/uv/src/lib.rs:3135`).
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

Initial triage searched open and closed issues and open, closed, and merged PRs using the two helper names,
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
