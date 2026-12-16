# Difference in how CPython and uv handle environment paths containing `..`

Issue: astral-sh/uv#23772

Classification: bug

## Summary

An absolute `UV_PROJECT_ENVIRONMENT` with a directory symlink followed by `..` can lead to different environment roots for `uv venv` and CPython startup. For `$root/dir/../otherdir` with `dir` pointing at `$root/another/dir`, uv creates the venv at `$root/another/otherdir`. When both candidate venvs exist, CPython launched through the original spelling reports `$root/otherdir` as its prefix.

## Classification

Confirmed a path interpretation discrepancy between creation with `uv venv` and direct CPython startup. The report gives the path layout and Python invocation but leaves the uv command, platform, and versions unspecified. It gives no last known-good version. No regression or duplicate has been established.

Maintainer feedback cautions against mirroring CPython's lexical handling and tentatively favors resolving the ambiguity before uv creates or inspects the environment, as proposed in astral-sh/uv#23865. The implementation still needs work; the PR is open and in draft. Direct invocation through the filesystem-resolved absolute path reported the prefix of the environment uv created.

## Proposed Fix

On Unix, the draft compares the filesystem-resolved and lexically normalized paths before creating or inspecting a venv. It uses the filesystem destination if neither path has a venv and reuses the sole existing venv if only one does. If both paths reach distinct venvs, it stops before modifying either and asks the user to select an explicit path. It compares environment roots rather than executable targets because distinct venvs can share the same base Python.

The draft adds tests for repeated `uv sync`, `uv run --no-sync` after creation, and rejection of `uv venv --clear` when both venvs exist. These are proposed behaviors, not additional reproduction results. The change would not affect Python launched directly through the original ambiguous path.

## Reproduction

**Outcome** Reproducible with installed uv 0.13.12 and system CPython 3.12.3 (`/usr/bin/python3`) on Ubuntu 24.04.5 LTS, Linux x86_64. The checks ran offline with temporary home, config, cache, and temp directories. The project has no dependencies or workspace configuration.

```bash
(
  root=$(mktemp -d "${TMPDIR:-/tmp}/uv-23772.XXXXXXXX")
  cd "$root" || exit
  export UV_CACHE_DIR="$root/cache"
  printf '[project]\nname = "path-prefix-check"\nversion = "0.1.0"\nrequires-python = ">=3.12"\n' > pyproject.toml
  mkdir -p another/dir
  ln -s "$root/another/dir" dir
  export UV_PROJECT_ENVIRONMENT="$root/dir/../otherdir"

  uv --offline --no-config venv --python /usr/bin/python3
  test -f "$root/another/otherdir/pyvenv.cfg"
  test ! -e "$root/otherdir"
  probe='import sys; print(sys.prefix, sys.base_prefix, sys.executable, sep="\n")'
  "$UV_PROJECT_ENVIRONMENT/bin/python" -I -c "$probe"
  "$root/another/otherdir/bin/python" -I -c "$probe"

  uv --offline --no-config venv --python /usr/bin/python3 "$root/otherdir"
  stat -c '%d:%i %n' "$UV_PROJECT_ENVIRONMENT/bin/python" \
    "$root/another/otherdir/bin/python" "$root/otherdir/bin/python"
  "$UV_PROJECT_ENVIRONMENT/bin/python" -I -c "$probe"
  "$root/another/otherdir/bin/python" -I -c "$probe"
  uv --offline --no-config run --no-sync python -I -c "$probe"
)
```

The first `uv venv` printed `dir/../otherdir` as the creation path and wrote `pyvenv.cfg` under `$root/another/otherdir`. Once both venvs existed, `stat` showed that the original spelling and the filesystem-resolved spelling reached the same `bin/python` symlink. The symlink under `$root/otherdir` had a different inode.

| Launch | `sys.prefix` with only the filesystem-resolved venv | `sys.prefix` with both venvs |
| --- | --- | --- |
| `$root/dir/../otherdir/bin/python` | `/usr` (the base prefix) | `$root/otherdir` |
| `$root/another/otherdir/bin/python` | `$root/another/otherdir` | `$root/another/otherdir` |

With both venvs present, direct startup through the original spelling also reported `$root/otherdir/bin/python` as `sys.executable`. `uv run --no-sync python` with the same `UV_PROJECT_ENVIRONMENT` reported that same executable and prefix. The checks cover venv creation, direct Python startup, and a launch with syncing disabled.

**Existing test coverage.** `create_venv_project_environment` in `crates/uv/tests/python/venv.rs` checks that `uv venv` honors a simple relative `UV_PROJECT_ENVIRONMENT` at a project root and uses the default location outside a project or from a child directory. `run_linked_environment_path` in `crates/uv/tests/project/run.rs` checks that `uv run` preserves a direct symlink alias in `sys.prefix` and `sys.executable`, and that an installed console-script shebang uses the alias. The symlink followed by `..` was absent from the integration tests found.

**Implementation context.** `crates/uv-workspace/src/workspace.rs:59` retains the spelling of an absolute `UV_PROJECT_ENVIRONMENT`. `crates/uv-virtualenv/src/virtualenv.rs:206` passes the location to filesystem directory creation. For existing environment discovery, `crates/uv-python-interpreter/src/environment.rs:210` preserves the invocation path when querying Python and takes the environment root from the reported prefix.

## Related

- astral-sh/uv#23865 (open draft pull request) proposes a fix for this issue by resolving ambiguous environment paths before uv creates a venv or invokes Python.
- astral-sh/uv#11048 (closed issue) concerns `UV_PROJECT_ENVIRONMENT`, symlink-sensitive interpreter discovery, and console-script shebangs written with the resolved interpreter path.
- astral-sh/uv#11083 (merged pull request) fixed astral-sh/uv#11048 by preserving the environment root and executable path before querying Python. Its coverage uses a symlink alias without parent traversal.
- astral-sh/uv#3012 (closed issue) concerns `uv venv --python ../cpython/python` losing a leading `..` during uv's normalization of a relative interpreter argument.
- astral-sh/uv#3013 (merged pull request) fixed astral-sh/uv#3012 by retaining leading parent components during path normalization.
- astral-sh/uv#21255 (open issue) concerns a wheel's relative path traversing a symlink inside a venv and placing a console script in the wrong directory.
- astral-sh/uv#21256 (open pull request) proposes lexical normalization for the installer paths in astral-sh/uv#21255. Its discussion covers agreement between stored paths and filesystem traversal.

## Search Scope

Prior triage searched open and closed GitHub issues and pull requests, merged commits, and linked maintainer discussions using `UV_PROJECT_ENVIRONMENT`, CPython, environment paths, parent traversal, symlink resolution, lexical normalization, `realpath`, `abspath`, `sys.prefix`, `sys.executable`, and `pyvenv.cfg`. It also reviewed astral-sh/uv#23158 (existing links inside an environment being created), astral-sh/uv#23538 (relative targets redirecting files in a symlinked venv), and astral-sh/uv#22494 (a cached `sys._base_executable`).
