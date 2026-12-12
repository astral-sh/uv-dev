# `uv run` exits prematurely on Windows when the child handles Ctrl+Break

Issue: astral-sh/uv#23729

Classification: bug

## Summary

On Windows 11 x86_64 build 26200, the reporter observed that sending `CTRL_BREAK_EVENT` to the console process group containing native uv 0.13.15 and its `uv run --script` child makes uv return `0xC000013A` after 0.006 s. The child's inherited stdout still reports `cleanup complete` and reaches EOF after 0.521 s. Direct Python 3.15.2 waits 0.522 s and returns the child's intended status, 42. The reporter expects uv to wait and propagate that status, as it does for Ctrl+C. The early return would prevent the caller from knowing when cancellation has completed or obtaining the child's status through uv.

## Classification

This is a child-wait bug report, not a request to forward a missing event: both runs in the report show child cleanup. The report also asks whether treating Ctrl+Break differently from Ctrl+C is intentional. No upgrade or last known-good version was reported. The Windows behavior has not been independently verified.

## Reproduction

**Outcome: `not_reproducible` on the available runner.** The report is sufficient to run a targeted reproduction, but this runner is Ubuntu 24.04.5 x86_64 with uv 0.13.12 (`x86_64-unknown-linux-gnu`) on PATH and Python 3.12.3. Its Python exposes neither `CTRL_BREAK_EVENT` nor `CREATE_NEW_PROCESS_GROUP`, so it cannot run the reported Windows console experiment.

- **Observed Linux control:** In a temporary directory with an isolated cache and no project or dependencies, ran `python3 cleanup.py direct.ready` and `uv --no-config run --offline --python <path-to-python3> --script cleanup.py uv.ready` in separate process groups. The inline script required Python `>=3.12`, registered a `SIGINT` handler before creating its ready marker, slept 500 ms after the signal, printed `cleanup complete`, and exited 42. After each ready marker, sent `SIGINT` to that process group; uv's stdin was a pseudo-terminal. Both launchers returned 42 and stdout reached EOF after 0.515 s with `cleanup complete`. This verifies the Unix control only, not Windows Ctrl+Break.
- **Windows follow-up:** Run from a real Windows console with native `uv.exe` 0.13.15 (`4beab0863`, `x86_64-pc-windows-msvc`) and Python 3.15.2, preferably on Windows 11 build 26200. In an isolated temp directory and cache, use a dependency-free inline script requiring Python `>=3.15.2` that registers `signal.SIGBREAK`, announces readiness, then takes 500 ms to clean up and exits 42. Launch `python.exe cleanup.py` and `uv.exe run --script cleanup.py` separately with `subprocess.CREATE_NEW_PROCESS_GROUP`, the same interpreter selected via `UV_PYTHON`, and `UV_OFFLINE=1`. After the child is ready, use `Popen.send_signal(signal.CTRL_BREAK_EVENT)` and record launcher status and wait time separately from stdout EOF. The key comparison is whether uv exits before cleanup with `0xC000013A` or waits and returns 42. No additional reporter configuration appears necessary; the missing prerequisite is a Windows console environment.
- **Existing tests:** No Windows process-group Ctrl+Break case was found under `crates/uv/tests/` or `crates/uv-client/tests/it/`. In `crates/uv/tests/project/run.rs`, `run_exit_code` checks that a PEP 723 script that calls `exit(42)` propagates 42 without any event, and `exit_status_signal` is Unix-only and checks that a child killed by signal 11 maps to status 139. In `crates/uv/tests/project/edit.rs`, `edit_interrupt_reverts_project` sends Unix SIGINT from a build backend to its parent and checks status 130 and rollback. None checks waiting for cleanup after a Windows Ctrl+Break.

## Related

- astral-sh/uv#5333 (closed without merge) — The superseded proposal registered a Windows `ctrl_break()` listener in `uv run` as part of a shutdown and forwarding design. It did not ship or establish the wait-and-return-child-status behavior requested here.
- astral-sh/uv#5395 (merged) — Made `uv run` and `uv tool run` defer to the child on Ctrl+C while waiting. It shipped in uv 0.2.29 and installed a `ctrl_c()` listener only; it is the closest shipped precedent, not a Ctrl+Break fix.
- astral-sh/uv#5257 (closed) — Reported the analogous symptom of uv exiting while its child still needed to handle an interrupt, but the trigger was Ctrl+C. It was closed by astral-sh/uv#5395.
- astral-sh/uv#14721 (open) — Discusses Windows console handling and mentions `CTRL_BREAK_EVENT` in a comment, but tracks interactive Ctrl+C in the `python -m uv` REPL, not process-group Ctrl+Break delivered to native `uv.exe`.
- astral-sh/uv#17500 (merged) — Introduced the shared Windows wrapper and trampoline handler that consumes Ctrl+Break, but did not wire it into the native `uv run` child-wait path. Its job-object work addresses forced termination, not graceful child cleanup.

## Supporting Evidence

- `crates/uv-project-commands/src/run.rs:1243` spawns the command and calls `run_to_completion`. `crates/uv-command-support/src/child.rs:365` starts only a Ctrl+C listener on Windows and waits for the child before processing its status. `docs/concepts/projects/run.md:99` describes deferring Ctrl+C to the child.
- Tokio 1.54.1 distinguishes `CTRL_C_EVENT` from `CTRL_BREAK_EVENT` in `tokio/src/signal/windows/sys.rs` and lets the next handler run if no listener accepts the event. Microsoft's `SetConsoleCtrlHandler` documentation describes the default exit handler, and its `GenerateConsoleCtrlEvent` documentation distinguishes group-targeted Ctrl+Break from Ctrl+C. This is consistent with the reported early exit, but does not confirm the cause.
- The separate `crates/uv-windows/src/ctrl_handler.rs:45` handler accepts console events for `uvw.exe`/`uvx.exe` wrappers and the Windows trampoline. Native `uv run` uses the `run_to_completion` path instead.

## Search Scope

Prior issue triage searched open and closed issues and open, closed, and merged pull requests in astral-sh/uv. It searched for Windows console events and status `0xC000013A`, plus early parent exit, child status propagation, graceful shutdown, and cancellation. It also checked console control handlers, process-group delivery, Ctrl+C/SIGINT forwarding, `run_to_completion`, and relevant pull request, commit, and release history.

Ruled out astral-sh/uv#11817 as the same bug: forced termination from Task Manager needs child termination, not time for cleanup. Its linked fix is astral-sh/uv#17500. Also ruled out astral-sh/uv#23519 and astral-sh/uv#23602: they concern a Unix `getpgid` race after the child exits on SIGINT. The Windows early exit in astral-sh/uv#22966 and its fix in astral-sh/uv#22977 concern invalid handle cleanup in the trampoline, not console control events.
