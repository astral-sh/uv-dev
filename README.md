# uv venv: report cancellation when declining to replace an existing environment

Issue astral-sh/uv#24134

Classification **bug**

## Summary

Running `uv venv` again with an existing `.venv` prompts for permission to replace it. After answering **no**, the reporter sees `Failed to create virtual environment` with `A virtual environment already exists at: .venv` as the cause. They want the interactive message to acknowledge the cancellation and confirm that uv preserved `.venv`. They leave the exit status open for script compatibility. The report lists CPython 3.11.6 and leaves the uv version and operating system unspecified.

The original replacement prompt and the later non-interactive refusal explain the shared error. No existing tracker was found for the message after an explicit “no”.

## Draft response

When you answer **no**, uv preserves `.venv`. The `Failed to create virtual environment` message makes that cancellation look like an unexpected failure. If you’d like to contribute, please make the interactive message confirm the cancellation and say that uv kept the existing environment. A message-only change can preserve the current exit status for scripts.

## Classification

Source inspection confirms that an explicit “no” stops replacement before any clearing and returns `Error::Exists`, which `uv venv` presents as a generic creation failure. That diagnostic misrepresents an intentional cancellation. The prompt originally shipped with this path in uv 0.8.0. The interactive sequence was verified from source without a runtime reproduction.

## Related

- astral-sh/uv#14309 — Require `uv venv --clear` before removing an existing directory (merged). Introduced the interactive replacement prompt in uv 0.8.0. Its patch already returned an already-exists error when the user answered “no”, establishing the history of the diagnostic.
- astral-sh/uv#1472 — `uv venv` overwrites existing virtual environment on subsequent run (closed). The original report concerned silent deletion on a second run and led to the confirmation prompt in astral-sh/uv#14309. The current report concerns the message after the prompt successfully prevents replacement.
- astral-sh/uv#17899 — uv fails to create an env when it already exists (open). Shows the same top-level creation error when nox invokes `uv venv` against an existing environment. That report concerns non-interactive reuse after uv 0.10.0, where no user declined a prompt.
- astral-sh/uv#17757 — Require `--clear` to remove virtual environments (merged). Made uv 0.10.0 refuse to replace existing environments without explicit opt-in in non-interactive runs. The patch changed the no-terminal branch and retained the existing error on an interactive “no”.

## Supporting evidence

- `crates/uv-console/src/lib.rs:50` maps the `n` and `N` keys to `false`. In `crates/uv-virtualenv/src/virtualenv.rs:168`, an explicit `false` returns `Error::Exists` before any replacement work. The no-terminal branch returns the same error independently.
- `crates/uv/src/commands/venv.rs:273` wraps the environment creation error as `VenvError::Creation`, whose display text is `Failed to create virtual environment`. The `create_venv` snapshot in `crates/uv/tests/python/venv.rs:45` covers the error with no terminal and exit code 2. It does not exercise answering **no**.
- `changelogs/0.8.x.md:50` records the introduction of the interactive prompt. `changelogs/0.10.x.md:20` records the transition to requiring explicit opt-in for non-interactive replacement.

## Search scope

Authenticated GitHub CLI searches covered open and closed issues and open, closed, and merged pull requests. Literal queries used the replacement prompt and both error fragments. Conceptual queries covered cancellation, overwrite protection, and exit status without Python version or OS filters. Indexed PR searches missed the known prompt change, so direct PR listings, merged commit searches, linked patches, and release notes supplemented them. I ruled out astral-sh/uv#14950 because it concerns input and cursor behavior, astral-sh/uv#14688 and astral-sh/uv#14691 because they concern a lingering prompt hint, astral-sh/uv#16163 because it concerns shell job control, and astral-sh/uv#15475 and astral-sh/uv#15795 because they concern opting out of the prompt with `--no-clear`.
