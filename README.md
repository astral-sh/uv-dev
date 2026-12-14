# Difference in how CPython and uv handle environment paths containing `..`

Issue: astral-sh/uv#23772

Classification: bug

## Summary

When `UV_PROJECT_ENVIRONMENT` contains a directory symlink followed by `..`, uv can create a virtual environment in one directory while CPython, launched through the same path spelling, selects another environment. The closest prior work preserves symlink spellings during interpreter discovery and fixes separate `..` normalization problems. None tracks the confirmed mismatch between where uv creates a venv and the prefix CPython selects.

## Draft response

I reproduced this on Linux with uv 0.13.15 and CPython 3.12.3. `uv venv` creates the environment where the filesystem resolves the symlink and `..`, but launching Python through that same spelling can select a different `sys.prefix`. For now, set `UV_PROJECT_ENVIRONMENT` to the intended directory's unambiguous absolute path (in your example, `/path/to/another/otherdir`) and use that same path to launch Python.

## Classification

Verified on Linux with uv 0.13.15 and CPython 3.12.3: `uv venv` created the environment at the filesystem-resolved `UV_PROJECT_ENVIRONMENT`, but invoking that venv's Python through the original symlink/`..` spelling selected a different prefix. The prior fixes cover different behaviors; this is neither a duplicate nor an established regression.

The mismatch is confirmed; the intended fix is not. Matching CPython's lexical interpretation would change the destination of uv's filesystem operations. Resolving the path before uv invokes Python would not change what happens when a user launches Python directly through the original spelling.

## Related

- astral-sh/uv#11048 (closed issue): Same `UV_PROJECT_ENVIRONMENT` and symlink-sensitive interpreter discovery, but uv wrote the resolved interpreter spelling into console-script shebangs. CPython was not redirecting a symlink-plus-`..` path to another environment.
- astral-sh/uv#11083 (merged pull request): Fixed astral-sh/uv#11048 by removing canonicalization of the environment root and executable before querying Python. This explains why uv preserves the invocation path today; it did not test parent traversal after a symlink.
- astral-sh/uv#3012 (closed issue): `uv venv --python ../cpython/python` lost a leading `..` during uv's own normalization and failed to find Python. This concerns a relative interpreter argument, not an environment root with a symlinked component or CPython startup.
- astral-sh/uv#3013 (merged pull request): Fixed astral-sh/uv#3012 by avoiding normalization that silently discarded leading parent components. It did not change how uv or CPython interprets `..` after a symlink in an environment path.
- astral-sh/uv#21255 (open issue): A relative path containing `..` traverses a symlink inside the venv and sends a console script to the wrong directory. It is a similar lexical-versus-filesystem mismatch, but the affected operation is wheel installation, not selection of the Python environment.
- astral-sh/uv#21256 (open pull request): Proposes lexical normalization for the installer paths in astral-sh/uv#21255. The maintainer discussion highlights why stored paths should agree with filesystem traversal; the change does not affect project environment selection or interpreter startup.

## Evidence

- In an isolated Linux reproduction, `dir` pointed to `another/dir`. With `UV_PROJECT_ENVIRONMENT` set to the absolute spelling ending in `dir/../otherdir`, `uv venv` wrote `pyvenv.cfg` under `another/otherdir`. Invoking `dir/../otherdir/bin/python` reported the base prefix when no venv existed at the lexical destination, then reported `otherdir` as `sys.prefix` after a second venv was created there. Using `another/otherdir` directly for both uv and Python selected the intended prefix.
- `crates/uv-workspace/src/workspace.rs:51` retains the spelling of an absolute `UV_PROJECT_ENVIRONMENT` and joins relative values to the workspace install path. `crates/uv-virtualenv/src/virtualenv.rs:205` creates the selected directory using the filesystem path. `crates/uv-python-interpreter/src/environment.rs:210` explains why the executable is queried without canonicalizing the root and shows that the discovered environment root is then taken from the interpreter's `sys.prefix`. This is a creation/startup mismatch, not a claim that every uv operation selects the filesystem-resolved environment.

## Search Scope

Searched open and closed issues and open, closed, and merged pull requests with `gh` using `UV_PROJECT_ENVIRONMENT`, CPython, environment paths, `..`, `sys.prefix`, `sys.executable`, and `pyvenv.cfg`, then searched for wrong-environment selection, parent traversal, symlink resolution, lexical normalization, canonicalization, `realpath`, and `abspath`. Checked merged commits, pull request titles across all states, and linked maintainer discussions. Ruled out astral-sh/uv#23158 (existing links inside the environment being created), astral-sh/uv#23538 (relative targets in symlinked venv redirect files), and astral-sh/uv#22494 (cached `sys._base_executable`, not the running interpreter's environment prefix).
