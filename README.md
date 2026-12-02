# uv run exits 2 with a child PID error after Ctrl-C on macOS

Issue: astral-sh/uv#23519

Classification: bug

## Summary

On macOS arm64, a process-group SIGINT can make `uv run` exit 2 with `Failed to get PID of child process` (`ESRCH`) instead of returning 130 without a uv error. Earlier PRs introduced the failing lookup, added the error text, and changed when SIGINT is forwarded; none fixed this failure. A downstream Plasmite issue records the same symptom through `uvx`.

## Draft response

Your reproducer exercises a bug in uv’s SIGINT handling. When the child’s process-group lookup returns `ESRCH`, `uv run` reports an internal error instead of collecting the child’s exit status. If SIGINT terminated the child, uv should return 130 without printing a uv error. The next step is to let uv finish waiting for the child in this case and verify the behavior with a regression test on macOS.

## Classification

This is a correctness bug: the SIGINT handler can abort on `getpgid` before collecting the child’s status, replacing the normal SIGINT result with a uv error. The same path is present in both reported versions, and prior fixes addressed different signal-delivery or status-reporting behavior. No upstream duplicate or prior fix for this lookup failure was found.

## Related

- astral-sh/uv#11009 (merged), Improve SIGINT handling in `uv run` — Introduced the fallible child `getpgid` call in the SIGINT branch. It fixed delivery to children that change process group, not failure of the lookup when a child exits.
- astral-sh/uv#13351 (merged), Add more context to errors in high level crates. — Added the exact `Failed to get PID of child process` message to the existing early return; it did not change how the lookup error is handled.
- astral-sh/uv#13925 (merged), Use TTY detection to determine if SIGINT forwarding is enabled — Changed the forwarding heuristic to fix missing or repeated SIGINT delivery in astral-sh/uv#12108 and astral-sh/uv#13919. Its diff leaves the failing `getpgid` call unchanged.
- sandover/plasmite#34 (open), Track Ctrl-C shutdown through uvx and Windows npx — The same reporter observed the exact diagnostic and exit 2 with `uvx` on Apple silicon. It links to astral-sh/uv#23519 as the upstream report and also covers a separate Windows `npx` issue.

## Supporting evidence

- The standalone reproducer waits for a Python child with the default SIGINT action to become ready, then signals both uv and the child with `killpg`. The reporter observed exit 2 in 10 of 10 trials with each of stock uv 0.13.7 and 0.13.12, and exit 130 with empty stderr in 10 of 10 trials with a locally patched 0.13.7. The macOS results are reporter-supplied, not independently reproduced here.
- The tagged source for both releases matches the checkout on this path. `crates/uv-project-commands/src/run.rs:1250` calls `run_to_completion`. In `crates/uv-command-support/src/child.rs:230`, the SIGINT branch competes with the child wait and propagates a failed `getpgid` immediately. If the wait completes with a signal, `crates/uv-command-support/src/child.rs:383` maps it to `128 + signal`. The CLI’s unexpected-error path prints the error chain (`crates/uv/src/lib.rs:3161`) and returns 2 (`crates/uv-command-support/src/lib.rs:78`).
- Release 0.13.12 was published December 1, 2026 at commit `093e301bd35d`. The older status-mapping fix in astral-sh/uv#10781 still applies when uv obtains a wait status; the reported failure occurs before that mapping. The reporter’s timing explanation is consistent with the code; their proposed `ESRCH` handling still needs macOS validation.

## Search scope

Searched open and closed issues and open, closed, and merged PRs via authenticated `gh` for the exact child-PID diagnostic, ESRCH, getpgid, and exit 130, then for Ctrl-C, SIGINT forwarding, process groups, and child exit status without platform or package constraints. PR keyword search returned no usable PR matches, so also checked PR listings, merged commit and file history, release-tag source, and linked discussions. Ruled out astral-sh/uv#11886 and astral-sh/uv#21758 (reporting an already-collected signal status), and astral-sh/uv#13018 (delaying forwarding after the process-group lookup).
