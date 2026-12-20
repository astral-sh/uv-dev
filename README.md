# uv venv: report cancellation when declining to replace an existing environment

Issue astral-sh/uv#24134

## Summary

A second run of `uv venv` prompts for permission to replace an existing `.venv`. After the user answers **no**, uv keeps the environment and reports `Failed to create virtual environment`, with `A virtual environment already exists at: .venv` as the cause. The reporter wants an explicit cancellation message that confirms uv kept the environment. The report leaves the exit status open for script compatibility. It lists CPython 3.11.6 and leaves the uv version and operating system unspecified.

## Classification

**Bug in the interactive diagnostic.** uv honors the user's answer and preserves the environment. The creation error and replacement hint obscure the result of that choice. In the current checkout, `crates/uv-virtualenv/src/virtualenv.rs` returns `Error::Exists` when the user declines, before the code that clears the environment. `crates/uv/src/commands/venv.rs` wraps that error with the generic creation diagnostic.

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

## Related

- astral-sh/uv#14309 (merged) introduced the interactive replacement prompt in uv 0.8.0. Its patch returned the already-exists error on an explicit **no**.
- astral-sh/uv#1472 (closed) reported silent replacement on a second run and led to the confirmation prompt in astral-sh/uv#14309.
- astral-sh/uv#17899 (open) reports the same top-level creation error when nox invokes `uv venv` non-interactively against an existing environment.
- astral-sh/uv#17757 (merged) made uv 0.10.0 require explicit opt-in for non-interactive replacement. The patch retained the existing error on an interactive **no**.

Earlier searches of issues and pull requests found no tracker dedicated to the diagnostic after an explicit **no**. Other prompt reports cover input and cursor behavior (astral-sh/uv#14950), a lingering hint (astral-sh/uv#14688 and astral-sh/uv#14691), shell job control (astral-sh/uv#16163), and opting out of the prompt with `--no-clear` (astral-sh/uv#15475 and astral-sh/uv#15795).
