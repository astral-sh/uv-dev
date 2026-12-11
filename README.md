# uv run exits 2 with a child PID error after Ctrl-C on macOS

Issue: astral-sh/uv#23519

Classification: bug

## Summary

The reporter encountered this during interactive use of `uvx plasmite follow`: Ctrl-C stopped the reader, but `uvx` printed `Failed to get PID of child process` and returned 2. The standalone `uv run` reproducer reports the same failure (`ESRCH: No such process`) after sending SIGINT to the process group on macOS arm64. The expected result is exit 130 with empty stderr. The scripted failure did not occur in the Linux triage environment; macOS was not available for independent verification.

## Classification

This is classified as a correctness bug: if the SIGINT handler receives `ESRCH` from the child process-group lookup, it returns an internal error instead of waiting for the child's exit status. Prior fixes addressed different signal-delivery or status-reporting behavior. No upstream duplicate or prior fix for this lookup failure was found in the issue search.

## Fix status

The reporter submitted astral-sh/uv#23602, which is open and unmerged as of December 11, 2026. The diff skips SIGINT forwarding when `getpgid` returns `ESRCH` and continues the wait loop so `wait()` can collect the child's exit status. Other lookup errors still propagate. EliteTK offered to review the narrow interim fix and raised broader signal-handling changes as a separate possibility, not a prerequisite.

The PR author reports that the standalone reproducer on Apple silicon returned 2 with the PID diagnostic in 10/10 trials on stock uv 0.13.7, and returned 130 with empty stderr in 10/10 trials with the patch on `main` (`5d50c01`). These are author-reported results, not independent verification. The PR does not add an automated regression test.

## Reproduction

**Outcome: `not_reproducible` on the available Linux runner; unverified on macOS.**

- **Reported interactive trigger:** Run `uvx plasmite follow` to stream messages without installing the tool. Press Ctrl-C while the reader is waiting for new messages. The reporter says the reader stopped; the failure was the PID diagnostic and exit 2 from `uvx`, not a failure to stop the child. The uv version for this interactive occurrence was not specified.
- **Reported scripted trials:** MacBook Pro M5, macOS arm64; macOS and Python versions not supplied. The reporter observed exit 2 with the PID diagnostic in 10/10 trials each on the official uv 0.13.12 release (`093e301bd`, December 1, 2026) and Homebrew uv 0.13.7. A locally patched uv 0.13.7 reportedly returned 130 with empty stderr in 10/10 trials. These are reporter-supplied results, not independent observations.
- **Local fixture:** Linux x86_64 (kernel `7.0.0-1018-aws`), installed uv 0.13.9, Python 3.12.3. There was no project, workspace, dependency group, or lockfile. The harness ran offline in an empty temporary directory with isolated home, config, cache, and data paths, uv config disabled, and Python downloads disabled. It passed the absolute Python interpreter path as `$python`:

  ```sh
  uv run --python "$python" python -c 'import os, signal, time; signal.signal(signal.SIGINT, signal.SIG_DFL); print("ready", os.getpid(), flush=True); time.sleep(30)'
  ```

  The Python harness launched uv in a new session with stdin from `/dev/null` and captured stdout and stderr. After reading the child's readiness marker, it verified that the child shared uv's process group and sent `os.killpg(uv_pid, signal.SIGINT)`.
- **Observed:** Exit 130 with empty stderr in 10/10 trials. In a second variant, the harness stopped uv before sending the group SIGINT, waited until the child had exited but was unreaped, then resumed uv. That also returned 130 with empty stderr in 10/10 trials. Before resuming uv, the harness could still look up the exited child's process group in all 10 trials on Linux. Neither variant emitted the PID diagnostic.
- **Coverage:** No integration test was found covering a group SIGINT to `uv run` while its child exits, or the resulting `getpgid` error. `crates/uv/tests/project/edit.rs`, `edit_interrupt_reverts_project`, sends SIGINT from the build backend directly to its parent and asserts exit 130 and manifest/lockfile rollback for interrupted project edits. It does not exercise `uv run` or the process-group lookup.
- **Next verification:** Run the no-project harness on macOS arm64 with stock uv 0.13.12 or 0.13.7 and compare with a build of astral-sh/uv#23602. Record the macOS and Python versions, which the original report did not specify. The Linux results do not rule out the reported macOS behavior.

## Related

- astral-sh/uv#23602 (open), Preserve child's exit status after SIGINT — The reporter's targeted fix for this issue; it lets uv collect the child's exit status on `ESRCH`.
- astral-sh/uv#11009 (merged), Improve SIGINT handling in `uv run` — Introduced the fallible child `getpgid` call in the SIGINT branch. It fixed delivery to children that change process group, not failure of the lookup when a child exits.
- astral-sh/uv#13351 (merged), Add more context to errors in high level crates. — Added the exact `Failed to get PID of child process` message to the existing early return; it did not change how the lookup error is handled.
- astral-sh/uv#13925 (merged), Use TTY detection to determine if SIGINT forwarding is enabled — Changed the forwarding heuristic to fix missing or repeated SIGINT delivery in astral-sh/uv#12108 and astral-sh/uv#13919. Its diff leaves the failing `getpgid` call unchanged.
- sandover/plasmite#34 (open), Track Ctrl-C shutdown through uvx and Windows npx — The same reporter observed the exact diagnostic and exit 2 with `uvx` on Apple silicon. It links to astral-sh/uv#23519 as the upstream report and also covers a separate Windows `npx` issue.

## Supporting evidence

- `crates/uv-project-commands/src/run.rs:1250` calls `run_to_completion`. In `crates/uv-command-support/src/child.rs:230`, the SIGINT branch competes with the child wait and propagates a failed `getpgid` immediately. If the wait completes with a signal, `crates/uv-command-support/src/child.rs:383` maps it to `128 + signal`. The older status-mapping fix in astral-sh/uv#10781 applies after uv obtains a wait status; the reported failure would occur before that mapping.
- Apple's public XNU source has `getpgid` return `ESRCH` when `proc_find` fails (`bsd/kern/kern_prot.c`), and the exit path marks a process invisible to `proc_find` when it enters the zombie list (`bsd/kern/kern_exit.c`). That differs from the observed Linux lookup for an exited, unreaped child and is consistent with the reporter's timing explanation. It is source evidence, not a runtime confirmation on the reporter's macOS version.

## Search scope

The issue-context search covered open and closed issues, pull requests, merged commit and file history, release-tag source, and linked discussions for the PID diagnostic, `ESRCH`, `getpgid`, and broader Ctrl-C and child-status behavior. It ruled out astral-sh/uv#11886 and astral-sh/uv#21758 (reporting an already-collected signal status), and astral-sh/uv#13018 (delaying forwarding after the process-group lookup). The reproduction pass also searched integration tests under `crates/uv/tests` and `crates/uv-client/tests/it` for signal handling, process-group signaling, the diagnostic, and assertions of exit 130.
