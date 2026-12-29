# uv venv: report cancellation when declining to replace an existing environment

Issue astral-sh/uv#24134

## Summary

A second run of `uv venv` prompts for permission to replace an existing `.venv`. The reporter answered **no** and saw `Failed to create virtual environment`, with `A virtual environment already exists at: .venv` as the cause. They asked for a cancellation message that confirms uv kept the environment. The report leaves the exit status open for script compatibility. It lists CPython 3.11.6 and leaves the uv version and operating system unspecified.

## Classification

**Bug in the interactive diagnostic.** The original code returned `Error::Exists` both when a user declined replacement and when uv had no terminal to ask. The CLI wrapped both outcomes in the same generic creation diagnostic and replacement hint. The interactive reproduction confirmed that uv honored the user's choice and preserved the environment.

## Reproduction

**Reproducible** with uv 0.13.12 (x86_64-unknown-linux-gnu) and system CPython 3.12.3 on Ubuntu 24.04.5 LTS. The run used the installed `uv` on `PATH`, a temporary working directory, home and cache, and no project or uv configuration. Python downloads were disabled. The second invocation ran in a pseudoterminal so uv would display the interactive prompt.

Run these commands from a terminal and press `n` at the second invocation's replacement prompt.

```sh
(
  venv_repro_dir=$(mktemp -d "${TMPDIR:-/tmp}/uv-24134.XXXXXX") || exit
  cd "$venv_repro_dir" || exit
  mkdir home
  export HOME="$PWD/home" TMPDIR="$PWD" UV_CACHE_DIR="$PWD/cache"
  export UV_NO_CONFIG=1 UV_OFFLINE=1 UV_PYTHON_DOWNLOADS=never
  uv venv
  printf 'existing environment\n' > .venv/keep.txt
  uv venv
  printf 'Exit status %s\n' "$?"
  cat .venv/keep.txt
  .venv/bin/python --version
)
```

The first invocation created `.venv` and exited with status 0. After `n`, the second invocation displayed the following and exited with status 2.

```text
✔ A virtual environment already exists at `.venv`. Do you want to replace it? · no
error: Failed to create virtual environment
  cause: A virtual environment already exists at: .venv

hint: Use the `--clear` flag or set `UV_VENV_CLEAR=1` to replace the existing virtual environment
```

The marker file survived, `pyvenv.cfg` retained its contents and inode, and `.venv/bin/python --version` still reported Python 3.12.3.

The `create_venv` integration test in `crates/uv/tests/python/venv.rs` creates `.venv`, snapshots the same diagnostic and exit status 2 on a second invocation without a terminal, and checks that `--clear` succeeds. The same module's `no_clear_with_existing_directory` test snapshots the diagnostic with `--no-clear`. The test search found coverage for those paths without an interactive answer.

## Fix

**Implemented in astral-sh/uv-dev#3769, which is open.** The virtual environment creation code now returns a distinct `ReplacementDeclined` outcome for an explicit **no**. `uv venv` prints `` Cancelled. Kept the existing virtual environment at `.venv`. `` to stderr and retains exit status 2 for script compatibility. Non-interactive refusal and `--no-clear` continue to produce the existing error. Other environment creation callers use policies that bypass this prompt.

The parent regression `venv::create_venv_decline_replacement` passed with the original error snapshot. After the snapshot was updated, it failed on the original creation error and replacement hint. With the fix, the test passes and confirms that the marker file survives and Python still uses the preserved environment as its prefix.

Focused debug-profile validation passed for `create_venv_decline_replacement`, `create_venv`, `no_clear_with_existing_directory`, `create_venv_then_allow_existing`, and `non_empty_dir_exists` in `crates/uv/tests/python/venv.rs`. The `python_find_venv` test in `crates/uv/tests/python/python_find.rs` also passed, confirming that Python discovery finds an environment created by `uv venv`. Formatting and `git diff --check` passed.

The contributor fix in astral-sh/uv#24238 is also open and targets this issue. Its patch prints `` Cancelled. Existing virtual environment at `.venv` left unchanged. `` to stderr and returns `ExitStatus::Failure`. The source maps that variant to process status 1, so the proposed change preserves a nonzero status and changes the observed value from 2 to 1. The patch adds no interactive regression test. The pseudoterminal test in astral-sh/uv-dev#3768 can verify the chosen message and exit status.

## Related

- astral-sh/uv#24238 (open) proposes the contributor fix and would return status 1 when the user declines replacement.
- astral-sh/uv-dev#3769 (open) preserves status 2 and updates the interactive regression test.
- astral-sh/uv-dev#3768 (parent regression) added the pseudoterminal test for declining replacement.
- astral-sh/uv#14309 (merged) introduced the interactive replacement prompt in uv 0.8.0. Its patch returned the already-exists error on an explicit **no**.
- astral-sh/uv#1472 (closed) reported silent replacement on a second run and led to the confirmation prompt in astral-sh/uv#14309.
- astral-sh/uv#17899 (open) reports the same top-level creation error when nox invokes `uv venv` non-interactively against an existing environment.
- astral-sh/uv#17757 (merged) made uv 0.10.0 require explicit opt-in for non-interactive replacement. The patch retained the existing error on an interactive **no**.

Earlier searches of issues and pull requests found no tracker dedicated to the diagnostic after an explicit **no**. Other prompt reports cover input and cursor behavior (astral-sh/uv#14950), a lingering hint (astral-sh/uv#14688 and astral-sh/uv#14691), shell job control (astral-sh/uv#16163), and opting out of the prompt with `--no-clear` (astral-sh/uv#15475 and astral-sh/uv#15795).
