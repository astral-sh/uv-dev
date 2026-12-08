# Correct way to use uv to manage user's site directory?

Issue: astral-sh/uv#23606

Classification: question

## Summary

The reporter wants `uv sync` to manage an exact set of user-site packages without risking other files in `~/.local`. They report losing the contents of that directory after a system or Homebrew Python update while using `UV_PROJECT_ENVIRONMENT` on Ubuntu 26.04 with uv 0.13.12. The closest threads establish that the user install scheme is unsupported and that project sync can recreate an incompatible virtual environment. Neither tracks exact user-site syncing, and the data-loss report does not establish that uv deleted a directory it did not recognize as a virtual environment.

## Draft response

uv doesn't support exact syncing into Python's user site (`pip install --user` uses a separate install scheme; see astral-sh/uv#2077). `UV_PROJECT_ENVIRONMENT` sets the path of the whole project environment, not just its `site-packages` directory. If `~/.local` was set up as a virtual environment and uv needs to recreate it, `uv sync` can clear the entire directory without prompting. The `Removed virtual environment` message comes after removal, and `--inexact` only changes package pruning, not environment replacement.

To keep exact syncing without putting the rest of `~/.local` at risk, unset `UV_PROJECT_ENVIRONMENT` in your dependency project and run `uv sync` there to use its default `.venv`. Use `uv run python` from that project to access those packages. If you prefer a custom location, point uv at a dedicated directory for that project only. Neither option installs packages into the user site of your system Python.

## Classification

This is primarily a question about a supported workflow. The source confirms that project sync may replace a directory it recognizes as a virtual environment, but rejects an ordinary nonempty custom target without `pyvenv.cfg` when it cannot reuse it. The report does not establish deletion outside the configured virtual environment, and no existing item tracks the same exact user-site workflow. The suggestion to warn or prompt before replacement is a separate potential improvement.

## Related

- astral-sh/uv#2077 (closed, not planned) — Canonical discussion of pip's `--user` install scheme. It establishes that uv does not support user-site installation; it does not track exact sync or project environment replacement.
- astral-sh/uv#23340 (closed, not planned) — Contains the reporter's original comment and the maintainer's advice against managing all of `~/.local` as a project environment. The original issue itself concerns a PEP 832 redirect file pointing to an incompatible external virtual environment, not a directly configured directory.
- astral-sh/uv#15603 (open) — Discusses project sync recreating an incompatible venv and explicitly compares `--active` with `UV_PROJECT_ENVIRONMENT`. It tracks expectations for `--active`, not exact sync of user-site packages or the use of `~/.local` as the venv root.
- astral-sh/uv#12884 (merged) — Made `uv sync` recreate an environment when its recorded Python version no longer matches the interpreter, addressing stale activation metadata after a system Python upgrade in astral-sh/uv#12461. This establishes that an interpreter upgrade can lead to intentional replacement, not that this was the exact trigger here.
- astral-sh/uv#17769 (closed, unmerged) — Proposed changing replacement behavior for `--active`; review discussed a prompt instead of an outright ban. It did not change behavior for directly configured project paths.
- astral-sh/uv#15923 (open) — Maintainers advised against using the whole `~/.local` as a virtual environment and distinguished that layout from `--user`. The reported problem there is `uv pip` interpreter discovery, not replacement during project sync.

## Supporting evidence

- `docs/concepts/projects/config.md:162` describes `UV_PROJECT_ENVIRONMENT` as the project venv path, with absolute paths used as-is. `docs/concepts/projects/sync.md:93` describes exact package syncing and what `--inexact` changes. `docs/pip/compatibility.md:278` documents the lack of `--user` support or automatic fallback to the user install scheme.
- In the `0.13.12` tag, `crates/uv-environment-operations/src/lib.rs:1053` checks whether the incompatible custom directory is a venv before replacing it. At `crates/uv-environment-operations/src/lib.rs:1129`, the ordinary directory replacement branch calls `clear_virtualenv` before printing the removal message. `crates/uv-fs/src/lib.rs:1057` removes directory contents, not just installed packages. The checkout test `sync_when_virtual_environment_incompatible_with_interpreter` at `crates/uv/tests/sync/sync.rs:15338` expects removal and recreation.
- The source establishes the replacement mechanism, not which interpreter check fired in this installation. The report contains neither the pre-upgrade directory contents nor a sync transcript. The reporter's linked blog was inaccessible, so the handoff does not assume any additional setup steps from it.

## Search scope

Searched open and closed issues and open, closed, and merged PRs for `UV_PROJECT_ENVIRONMENT`, `~/.local`, `Removed virtual environment`, `pyvenv.cfg`, `--user`, user site-packages and the user install scheme, exact sync and orphaned dependencies, and environment recreation, overwrite prompts, and Python upgrades. Followed the redirect, active-environment, and interpreter-upgrade threads to their PRs. Ruled out astral-sh/uv#23363 and astral-sh/uv#23542 because they concern redirect files, astral-sh/uv#21364 and astral-sh/uv#21464 because they concern inline scripts deleting non-venv directories, and astral-sh/uv#1472 and astral-sh/uv#14309 because they concern direct `uv venv` invocations, not `uv sync`.
