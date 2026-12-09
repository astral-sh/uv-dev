# Correct way to use uv to manage user's site directory?

Issue: astral-sh/uv#23606

Classification: question

## Summary

The reporter wants exact package syncing without risking unrelated files in `~/.local`. They clarified that frequently used packages must be importable by their existing `python3` from any working directory, including scripts with an unchanged `#!/usr/bin/python3` shebang. They report losing the contents of `~/.local` after a system or Homebrew Python update on Ubuntu 26.04 with uv 0.13.12 (Homebrew, x86_64). Their linked write-up, “Venv at home,” describes making `~/.local` itself a virtual environment with a hand-written `pyvenv.cfg` and a symlink to Python, then pointing `UV_PROJECT_ENVIRONMENT` at it. That is different from using Python's version-specific user site as an install target. A simulated Python upgrade reproduced deletion of unrelated files when uv recreated the configured virtual environment.

## Reproduction

**Outcome: reproducible.** Tested with the installed uv 0.13.12 (`x86_64-unknown-linux-gnu`) on Ubuntu 24.04.5, using CPython 3.13.18 and 3.14.10. All fixtures, the home directory, and caches were isolated in temporary directories; uv ran offline with configuration and Python downloads disabled. The report does not give the original Python versions, link state, or `uv sync` output, so the exact trigger on the reporter's machine remains unconfirmed.

Minimal reproduction: make a temporary home and a separate project with no dependencies. Give the project the same Python range as the write-up, `>=3.12, <4.0`. Substitute the paths to installed CPython 3.13.18 and 3.14.10 for `PY_OLD` and `PY_NEW` below. The two temporary interpreter paths simulate an old installation being removed after an upgrade makes the new one available on `PATH`.

```sh
set -eu
uv_bin=$(command -v uv)
tmp=$(mktemp -d)
export HOME="$tmp/home" UV_CACHE_DIR="$tmp/cache" TMPDIR="$tmp/tmp"
export XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data" XDG_CACHE_HOME="$tmp/xdg-cache"
export UV_PROJECT_ENVIRONMENT="$HOME/.local"
export PATH="$tmp/new/bin:/usr/bin:/bin"
mkdir -p "$TMPDIR" "$tmp/project" "$tmp/old/bin" "$tmp/new/bin" \
  "$HOME/.local/bin" "$HOME/.local/share"
ln -s "$PY_OLD" "$tmp/old/bin/python3"
ln -s "$PY_NEW" "$tmp/new/bin/python3"
ln -s "$tmp/old/bin/python3" "$HOME/.local/bin/python3"
printf 'include-system-site-packages = true\n' > "$HOME/.local/pyvenv.cfg"
touch "$HOME/.local/share/keep-me"
cd "$tmp/project"
cat > pyproject.toml <<'EOF'
[project]
name = "repro"
version = "0.1.0"
requires-python = ">=3.12, <4.0"
dependencies = []
EOF
"$uv_bin" --no-config --offline --no-python-downloads sync </dev/null
test -f "$HOME/.local/share/keep-me"
unlink "$tmp/old/bin/python3"
"$uv_bin" --no-config --offline --no-python-downloads sync </dev/null
test ! -e "$HOME/.local/share/keep-me"
```

The first sync succeeded and kept the marker. After the interpreter link went dangling, the second sync succeeded without prompting, selected Python 3.14.10, printed `Removed virtual environment at:` followed by `Creating virtual environment at:`, and left the unrelated `share/keep-me` file gone. No packages were installed, so this was whole-environment replacement, not exact package pruning.

- With the same hand-written `pyvenv.cfg` and an interpreter link that **continued to work** after switching from 3.13.18 to 3.14.10, `uv sync` reused the environment and preserved the marker. A version change alone was not sufficient in that setup.
- With a venv created by `uv venv --allow-existing --python "$stable" "$HOME/.local"`, switching the temporary `$stable` interpreter from 3.13.18 to 3.14.10 reproduced deletion even though the link still worked: before the second sync, the venv's Python ran as 3.14.10 while `pyvenv.cfg` recorded `version_info = 3.13.18`.
- Pointing `UV_PROJECT_ENVIRONMENT` at an ordinary nonempty directory with no `pyvenv.cfg` or Python executable produced exit 2 (`no Python executable was found`) and preserved the marker.
- A separate workflow check ran `uv pip sync --python "$python" --target "$site_dir" requirements.txt`, where `site_dir` came from `"$python" -m site --user-site` for the base interpreter. Python could import the local test wheel from that directory. Its console script landed in `site-packages/bin`, not `~/.local/bin`. Syncing an empty requirements file with `--allow-empty-requirements` removed the package and preserved markers elsewhere in `~/.local`.

Existing coverage in `crates/uv/tests/sync/sync.rs`: `sync_custom_environment_path` expects a non-venv custom path to be rejected and an incompatible custom venv containing an extra file to be recreated; it does not assert deletion of the extra file. `sync_when_virtual_environment_incompatible_with_interpreter` tests stale `version` and `version_info` keys separately and verifies recreation and rewritten metadata. `target_built_distribution` in `crates/uv/tests/pip/pip_sync.rs` checks installation and replacement in an explicit target, plus console script placement in the target's `bin` directory.

## Draft response

`uv sync` has no `--user` install mode (see astral-sh/uv#2077). `UV_PROJECT_ENVIRONMENT` sets the root of the whole project environment, not just its `site-packages`. With `~/.local` configured as a venv, `uv sync` can replace the whole directory without prompting when it cannot reuse the environment. `Removed virtual environment` comes after removal, and `--inexact` only changes package pruning, not environment replacement.

To keep exact syncing without putting the rest of `~/.local` at risk, unset `UV_PROJECT_ENVIRONMENT` in your dependency project and run `uv sync` there to use its default `.venv`. Use `uv run python` from that project to access those packages. If you prefer a custom location, point uv at a dedicated directory for that project only. Neither option installs packages into the user site of your system Python.

If the goal is specifically to import packages from your base Python's user site, an explicit directory target is a narrower workaround. With a fully resolved requirements file (for example, from `uv pip compile pyproject.toml -o requirements.txt`), point `uv pip sync --python "$python" --target "$("$python" -m site --user-site)" requirements.txt` at that Python's user-site directory, not at `~/.local`. This prunes other packages in that target. It is not the `--user` install scheme: the path is Python-version-specific, and console scripts go into `bin` under the target rather than the standard user scripts directory.

## Workflow notes

- A repository member suggested a launcher that forwards arguments to a dedicated project's interpreter: `exec uv run --project /absolute/path/to/dependency-project -- python "$@"`. This works from any working directory, but only when the caller uses the launcher: `#!/usr/bin/python3` invokes that interpreter directly and bypasses `PATH`. For callers that can opt in, use a distinct name such as `project-python` to avoid shadowing the interpreter uv may need to discover. Keep `UV_PROJECT_ENVIRONMENT` unset or pointed at a dedicated directory. Use `uv run --exact` if every launch must also prune extraneous packages; plain `uv run` is inexact by default (`docs/concepts/projects/sync.md:93`).
- The comment also raised `uv pip install --exact` with `--prefix ~/.local`, but did not recommend it as a safe substitute for the user install scheme. `--prefix` uses a virtualenv-style layout under the prefix (`crates/uv-cli/src/lib.rs:2168`, `crates/uv-python-interpreter/src/interpreter.rs:550`). Exact install can uninstall packages; uninstall skips wheel `RECORD` paths outside the allowed install scheme, but that boundary can include the prefix root as the data directory (`crates/uv-install-wheel/src/uninstall.rs:173`). It does not isolate unrelated files within a shared prefix. No such uninstall was reported or reproduced here; it is distinct from whole-environment recreation.
- The tested `uv pip sync --target` workaround is a closer fit for imports by the existing interpreter. Derive the target with `/usr/bin/python3 -m site --user-site` and select that same interpreter with `--python /usr/bin/python3`. This works for imports only when that interpreter enables its user site. Recompute the target after a Python minor-version upgrade, and check other `python3` installations separately if they use different user-site directories. Exact sync prunes other packages in the target, and this is not equivalent to `--user` for console script placement. The prior check verified imports with the selected interpreter, not the reporter's shebang scripts.

## Classification

This is primarily a question about a supported workflow. A repository member confirmed on astral-sh/uv#23606 that recreating an incompatible project virtual environment is intentional, not an error, and that pointing project sync at `~/.local` assumes the whole directory is disposable. The reproduced data loss is inside a directory explicitly made into and configured as a project virtual environment. It is not evidence of deletion outside that environment or of a regression in uv 0.13.12. No existing item identified tracks the same exact user-site workflow. A warning or prompt before replacing a configured environment is a separate potential improvement.

## Related

- astral-sh/uv#2077 (closed, not planned) — Canonical discussion of pip's `--user` install scheme. It establishes that uv does not support user-site installation; it does not track exact sync or project environment replacement.
- astral-sh/uv#23340 (closed, not planned) — Contains the reporter's original comment and the maintainer's advice against managing all of `~/.local` as a project environment. The original issue itself concerns a PEP 832 redirect file pointing to an incompatible external virtual environment, not a directly configured directory.
- astral-sh/uv#15603 (open) — Discusses project sync recreating an incompatible venv and explicitly compares `--active` with `UV_PROJECT_ENVIRONMENT`. It tracks expectations for `--active`, not exact sync of user-site packages or the use of `~/.local` as the venv root.
- astral-sh/uv#12884 (merged) — Made `uv sync` recreate an environment when its recorded Python version no longer matches the interpreter, addressing stale activation metadata after a system Python upgrade in astral-sh/uv#12461. This establishes that an interpreter upgrade can lead to intentional replacement, not that this was the exact trigger here.
- astral-sh/uv#17769 (closed, unmerged) — Proposed changing replacement behavior for `--active`; review discussed a prompt instead of an outright ban. It did not change behavior for directly configured project paths.
- astral-sh/uv#15923 (open) — Maintainers advised against using the whole `~/.local` as a virtual environment and distinguished that layout from `--user`. The reported problem there is `uv pip` interpreter discovery, not replacement during project sync.

## Supporting evidence

- `docs/concepts/projects/config.md:162` describes `UV_PROJECT_ENVIRONMENT` as the project venv path, with absolute paths used as-is. `docs/concepts/projects/sync.md:93` describes exact package syncing and what `--inexact` changes. `docs/pip/compatibility.md:278` documents the lack of `--user` support or automatic fallback to the user install scheme.
- In the checkout, `crates/uv-environment-operations/src/lib.rs:1053` checks for `pyvenv.cfg` before replacing an incompatible ordinary directory. The replacement branch calls `clear_virtualenv` before printing the removal message, and `crates/uv-fs/src/lib.rs:1068` removes directory contents, not just installed packages.
- The uv 0.13.12 release notes do not describe a change to project environment replacement. The older compatibility check is recorded in `changelogs/0.6.x.md:764` under astral-sh/uv#12884. The report describes a Python upgrade, not an upgrade from a known-good uv version.

## Search scope

Searched open and closed issues and open, closed, and merged PRs for `UV_PROJECT_ENVIRONMENT`, `~/.local`, `Removed virtual environment`, `pyvenv.cfg`, `--user`, user site-packages and the user install scheme, exact sync and orphaned dependencies, and environment recreation, overwrite prompts, and Python upgrades. Followed the redirect, active-environment, and interpreter-upgrade threads to their PRs. Ruled out astral-sh/uv#23363 and astral-sh/uv#23542 because they concern redirect files, astral-sh/uv#21364 and astral-sh/uv#21464 because they concern inline scripts deleting non-venv directories, and astral-sh/uv#1472 and astral-sh/uv#14309 because they concern direct `uv venv` invocations, not `uv sync`.
