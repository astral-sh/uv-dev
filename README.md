# `uv add --index <name>=...` in a workspace member can change existing dependencies' index

Issue astral-sh/uv#17610

## Summary

Running `uv add --package child --index test-index=https://pypi.org/simple flask` adds a PyPI definition of `test-index` to the member's `pyproject.toml`. The member previously inherited the workspace root's TestPyPI definition. Its existing `requests` source still names `test-index`, which now resolves to PyPI in that member.

## Classification

**Bug.** Adding one dependency silently changes the registry used by an existing dependency's source pin. Member-first lookup is covered by an integration test for indexes already declared in both files. The reported behavior concerns the member declaration created by `uv add` and its effect on a pin that was already present.

## Reproduction

**Reproducible** on Linux x86_64 with CPython 3.12.3, using both the installed uv 0.13.12 and the reported uv 0.9.26. The report specifies Linux 6.12.63_1 x86_64 and leaves the Python version unspecified. The uv 0.9.26 binary was installed into a temporary directory for comparison. The workspace, virtual environment, and uv cache were also isolated in temporary directories.

Create the following files in a temporary workspace.

`pyproject.toml`

```toml
[project]
name = "parent"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = []

[tool.uv.workspace]
members = ["child"]

[[tool.uv.index]]
name = "test-index"
url = "https://test.pypi.org/simple"
```

`child/pyproject.toml`

```toml
[project]
name = "child"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = ["requests"]

[tool.uv.sources]
requests = { index = "test-index" }
```

Run from the workspace root with CPython 3.12 on `PATH`, inspecting the `requests` entry in `uv.lock` after each command.

```sh
uv sync --python "$(command -v python3)"
uv add --index test-index=https://pypi.org/simple --package child flask
```

Both versions completed both commands successfully. After `sync`, `uv.lock` recorded `requests==2.5.4.1` from `https://test.pypi.org/simple`. After `add`, it recorded `requests==2.34.2` and `flask==3.1.3` from `https://pypi.org/simple`. The root manifest was unchanged. The member manifest retained `requests = { index = "test-index" }`, added the same source pin for `flask`, and declared `test-index` at the PyPI URL.

On uv 0.13.12, a fresh `uv lock` in a copy containing only the updated manifests also resolved `requests` from PyPI, confirming that the saved configuration produces the switch without the CLI flag or the previous lockfile. In a separate copy of the original workspace, using `--index flask-index=https://pypi.org/simple` kept `requests` on TestPyPI and added `flask` from PyPI.

The integration test `lock_repeat_named_index_member` in `crates/uv/tests/lock/lock.rs` starts with the same index name declared at the root and in the member, then snapshots the member URL as the pinned package's locked registry. The `add_index` test in `crates/uv/tests/project/edit.rs` exercises writing a CLI index to a single project and pinning a newly added dependency. The workspace reproduction exercises the transition from an inherited pin to a member declaration.

## Fix

`uv add` now rejects a new member index when its name matches a workspace-root index at a different URL. The error asks for a distinct name and occurs before the member manifest is saved. The check compares canonical URLs, including workspace-relative index paths. Reusing the same URL and updating an index already declared in the member both succeeded in focused checks.

The write exposed two forms of the same collision. During a regular add, the CLI index takes precedence during resolution. Saving it to the member then makes it take precedence over the inherited index in later locks. A frozen add also saved the declaration. With the source pin in the workspace root, it left the old registry in the existing lockfile and switched the registry on the next fresh lock. The fix checks the declaration before either form of add can save it.

The original regression from astral-sh/uv-dev#3462 passed while asserting the switch. With the corrected expectations, it failed on the original code when the conflicting add succeeded and installed `a==2.0.0`. The frozen regression also failed because the command accepted the collision. Both pass with the fix. The parent regression checks that the rejected command preserves both manifests and the lockfile, then adds the new dependency under a distinct index name and recreates the lock from the manifests. The frozen regression verifies the rejected edit and a fresh lock for a member that inherits its source pin from the root.

Seven focused debug-profile integration tests passed across the project edit and lock suites. They cover both regressions, existing index insertion and selection by name, updating the default index, precedence for indexes declared directly in both manifests, and command-line precedence for `uv lock`. Formatting and diff checks passed.

## Related

- astral-sh/uv#17455 (merged) discusses astral-sh/uv#17610 in review and explains that `uv add` saves the index to the member, where it takes precedence over the root for named source pins. The PR shipped selection of existing indexes by name in uv 0.12.5.
- astral-sh/uv#17736 (open) proposes documenting how a member's named source can look up a workspace-root index.
- astral-sh/uv#19758 (open) reports a different collision within one file. A new name for an existing URL leaves the old name undeclared.
- astral-sh/uv#20678 (open) reports the same write to a member's manifest, with a subsequent failure to find packages that need to search an implicit index.
- astral-sh/uv#20922 (open) proposes a fix for astral-sh/uv#20678 that makes unpinned dependencies search member indexes.

The related-issue search also reviewed astral-sh/uv#12483 for unnamed index priority, astral-sh/uv#11804 and astral-sh/uv#11824 for duplicate declarations within one file, and astral-sh/uv#19759 and astral-sh/uv#19818 for a stale index format after a same-file URL update.

Pull request: https://github.com/astral-sh/uv-dev/pull/3463
