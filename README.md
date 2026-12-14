# Difference in how CPython and uv handle environment paths containing `..`

Issue: astral-sh/uv#23772

Classification: bug

## Summary

When an absolute `UV_PROJECT_ENVIRONMENT` contains a directory symlink followed by `..`, `uv venv` creates the environment at the filesystem-resolved destination. CPython launched through the same spelling can report a different `sys.prefix`, even though the path reaches the intended executable.

## Classification

Confirmed environment selection mismatch between `uv venv` and direct CPython startup. The report does not specify a command for uv, a platform, versions, or a last known-good version. The reproduction confirms the reported discrepancy for creation and direct startup, not for every uv command. No duplicate or regression has been established.

The desired behavior is a design decision: matching the observed CPython prefix would change where uv writes files, and resolving the path only for uv-managed launches would not change direct CPython startup. As a workaround, use the intended directory's resolved absolute path for both `UV_PROJECT_ENVIRONMENT` and the Python invocation.

## Reproduction

**Outcome: reproducible.** Tested the installed uv 0.13.12 with system CPython 3.12.3 (`/usr/bin/python3`) on Ubuntu 24.04.5 LTS, Linux x86_64. The reproduction ran offline in a fresh temporary directory with isolated home, temp, and cache directories. It needs no dependencies or workspace configuration beyond the minimal project metadata.

```bash
root=$(mktemp -d)
cd "$root"
export UV_CACHE_DIR="$root/cache"
printf '[project]\nname = "path-prefix-check"\nversion = "0.1.0"\n' > pyproject.toml
mkdir -p another/dir
ln -s "$root/another/dir" dir
export UV_PROJECT_ENVIRONMENT="$root/dir/../otherdir"

uv --offline --no-config venv --python /usr/bin/python3
test -f "$root/another/otherdir/pyvenv.cfg"
test ! -e "$root/otherdir"
"$UV_PROJECT_ENVIRONMENT/bin/python" -I -c 'import sys; print(sys.prefix)'
"$root/another/otherdir/bin/python" -I -c 'import sys; print(sys.prefix)'

uv --offline --no-config venv --python /usr/bin/python3 "$root/otherdir"
"$UV_PROJECT_ENVIRONMENT/bin/python" -I -c 'import sys; print(sys.prefix)'
"$root/another/otherdir/bin/python" -I -c 'import sys; print(sys.prefix)'
```

The first `uv venv` reported `dir/../otherdir` and wrote `pyvenv.cfg` under `$root/another/otherdir`, not `$root/otherdir`. The original and resolved executable paths had the same device and inode before the second venv was created. Their reported prefixes differed:

| Launch path | Only the filesystem-resolved venv exists | After creating a venv at `$root/otherdir` |
| --- | --- | --- |
| `$root/dir/../otherdir/bin/python` | `/usr` (base prefix) | `$root/otherdir` |
| `$root/another/otherdir/bin/python` | `$root/another/otherdir` | `$root/another/otherdir` |

**Existing test coverage:** `create_venv_project_environment` in `crates/uv/tests/python/venv.rs` checks whether `uv venv` honors a simple relative `UV_PROJECT_ENVIRONMENT` inside and outside a project root. `run_linked_environment_path` in `crates/uv/tests/project/run.rs` checks that `uv run` preserves a direct symlink alias in `sys.prefix` and `sys.executable`, and that a console-script shebang uses that alias. Neither test traverses `..` after a symlink. No integration test for this exact combination was found.

**Implementation context:** `crates/uv-workspace/src/workspace.rs:51` retains the spelling of an absolute `UV_PROJECT_ENVIRONMENT`, and `crates/uv-virtualenv/src/virtualenv.rs:206` passes the path to filesystem directory creation. Separately, `crates/uv-python-interpreter/src/environment.rs:210` preserves the invocation path when querying an existing environment and uses the interpreter's reported prefix as its root. The reproduction measures the creation destination and direct Python startup; it does not test that discovery path.

## Related

- astral-sh/uv#11048 (closed issue): Same `UV_PROJECT_ENVIRONMENT` and symlink-sensitive interpreter discovery, but uv wrote the resolved interpreter spelling into console-script shebangs. CPython was not redirecting a symlink-plus-`..` path to another environment.
- astral-sh/uv#11083 (merged pull request): Fixed astral-sh/uv#11048 by removing canonicalization of the environment root and executable before querying Python. This explains why uv preserves the invocation path today; it did not test parent traversal after a symlink.
- astral-sh/uv#3012 (closed issue): `uv venv --python ../cpython/python` lost a leading `..` during uv's own normalization and failed to find Python. This concerns a relative interpreter argument, not an environment root with a symlinked component or CPython startup.
- astral-sh/uv#3013 (merged pull request): Fixed astral-sh/uv#3012 by avoiding normalization that silently discarded leading parent components. It did not change how uv or CPython interprets `..` after a symlink in an environment path.
- astral-sh/uv#21255 (open issue): A relative path containing `..` traverses a symlink inside the venv and sends a console script to the wrong directory. It is a similar lexical-versus-filesystem mismatch, but the affected operation is wheel installation, not selection of the Python environment.
- astral-sh/uv#21256 (open pull request): Proposes lexical normalization for the installer paths in astral-sh/uv#21255. The maintainer discussion highlights why stored paths should agree with filesystem traversal; the change does not affect project environment selection or interpreter startup.

## Search Scope

Searched open and closed issues and open, closed, and merged pull requests with `gh` using `UV_PROJECT_ENVIRONMENT`, CPython, environment paths, `..`, `sys.prefix`, `sys.executable`, and `pyvenv.cfg`, then searched for wrong-environment selection, parent traversal, symlink resolution, lexical normalization, canonicalization, `realpath`, and `abspath`. Checked merged commits, pull request titles across all states, and linked maintainer discussions. Ruled out astral-sh/uv#23158 (existing links inside the environment being created), astral-sh/uv#23538 (relative targets in symlinked venv redirect files), and astral-sh/uv#22494 (cached `sys._base_executable`, not the running interpreter's environment prefix).
