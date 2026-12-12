# `uv run` exits prematurely on Windows when the child handles Ctrl+Break

Issue: astral-sh/uv#23729

Classification: bug

## Summary

On Windows 11 with uv 0.13.15, sending `CTRL_BREAK_EVENT` to the console process group containing `uv run --script` and its child reportedly makes uv return `0xC000013A` immediately. The child receives the event, finishes its cleanup roughly half a second later, and exits with status 42. The direct-Python control waits for the same cleanup and returns 42. The early uv exit prevents the caller from knowing when cancellation is complete or getting the child's exit status through uv.

The native Windows wait path handles Ctrl+C but not Ctrl+Break. The older Ctrl+C fix and a superseded proposal that listened for Ctrl+Break are the closest precedents; neither shipped a Ctrl+Break fix for native `uv run`.

## Draft response

Thanks for including the direct-Python comparison. The Windows `uv run` wait path handles Ctrl+C but does not register a Ctrl+Break listener. In your repro the child already receives Ctrl+Break, so uv should stay alive while the child cleans up and then return its exit status, rather than send another event. The next step is a Windows regression test that sends Ctrl+Break to the process group and verifies that `uv run` waits for cleanup and returns 42.

## Classification

This is a bug in the child-wait behavior, not a request to forward an event that the child never receives. The reported control and uv runs both show child cleanup; only uv returns before it is done and loses the child's status. The source confirms that `uv run` has no equivalent to its Ctrl+C handling for Ctrl+Break. The older merged change was scoped to Ctrl+C, and the earlier proposal that registered a Ctrl+Break listener did not merge, so there is no evidence this is a regression or that another issue already tracks this behavior.

## Related

- astral-sh/uv#5333 (closed without merge) — The superseded proposal registered a Windows `ctrl_break()` listener in `uv run` as part of a shutdown and forwarding design. It did not ship or establish the wait-and-return-child-status behavior requested here.
- astral-sh/uv#5395 (merged) — Made `uv run` and `uv tool run` defer to the child on Ctrl+C while waiting. It shipped in uv 0.2.29 and installed a `ctrl_c()` listener only; it is the closest shipped precedent, not a Ctrl+Break fix.
- astral-sh/uv#5257 (closed) — Reported the analogous symptom of uv exiting while its child still needed to handle an interrupt, but the trigger was Ctrl+C. It was closed by astral-sh/uv#5395.
- astral-sh/uv#14721 (open) — Discusses Windows console handling and mentions `CTRL_BREAK_EVENT` in a comment, but tracks interactive Ctrl+C in the `python -m uv` REPL, not process-group Ctrl+Break delivered to native `uv.exe`.
- astral-sh/uv#17500 (merged) — Introduced the shared Windows wrapper and trampoline handler that consumes Ctrl+Break, but did not wire it into the native `uv run` child-wait path. Its job-object work addresses forced termination, not graceful child cleanup.

## Supporting Evidence

- The reporter used native `uv.exe` in a new console process group and sent the break only after the child was ready. Direct Python returned 42 after 0.522 seconds; `uv run --script` returned `0xC000013A` after 0.006 seconds, and the child's stdout reached EOF with `cleanup complete` after 0.521 seconds. These are reported Windows results, not an independent reproduction.
- `crates/uv-project-commands/src/run.rs:1243` spawns the command and calls `run_to_completion`. `crates/uv-command-support/src/child.rs:365` starts only a Ctrl+C listener on Windows and waits for the child before processing its status. `docs/concepts/projects/run.md:99` describes deferring Ctrl+C to the child.
- Tokio 1.54.1 distinguishes `CTRL_C_EVENT` from `CTRL_BREAK_EVENT` in `tokio/src/signal/windows/sys.rs` and lets the next handler run if no listener accepts the event. Microsoft's `SetConsoleCtrlHandler` documentation describes the default exit handler, and its `GenerateConsoleCtrlEvent` documentation distinguishes group-targeted Ctrl+Break from Ctrl+C. This is consistent with the reported early exit without requiring a failure to deliver the event to the child.
- The separate `crates/uv-windows/src/ctrl_handler.rs:45` handler accepts console events for `uvw.exe`/`uvx.exe` wrappers and the Windows trampoline. Native `uv run` uses the `run_to_completion` path instead.

## Search Scope

Queried open and closed issues and open, closed, and merged pull requests in astral-sh/uv with authenticated GitHub CLI searches. Literal searches included Ctrl+Break, `CTRL_BREAK_EVENT`, `CTRL_C_EVENT`, `SIGBREAK`, `GenerateConsoleCtrlEvent`, and `0xC000013A`. Symptom searches covered early parent exit, waiting for a child and returning its status, and graceful shutdown or cancellation without requiring Windows or a Python version. Separate fix searches covered console control handlers, process-group delivery, Ctrl+C/SIGINT forwarding, `run_to_completion`, and uv 0.13.15. Followed issue comments and linked PRs, reviewed their diffs, and checked recent PRs and commit and release history.

Ruled out astral-sh/uv#11817 as the same bug: forced termination from Task Manager needs child termination, not time for cleanup. Its linked fix is astral-sh/uv#17500. Also ruled out astral-sh/uv#23519 and astral-sh/uv#23602: they concern a Unix `getpgid` race after the child exits on SIGINT. The Windows early exit in astral-sh/uv#22966 and its fix in astral-sh/uv#22977 concern invalid handle cleanup in the trampoline, not console control events.
