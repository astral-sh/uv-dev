# `uv add --index <name>=...` in a workspace member can change existing dependencies' index

Issue astral-sh/uv#17610

**Classification** `bug`

## Summary

The report uses uv 0.9.26 on Linux. The workspace root defines the named index `test-index` at TestPyPI. The child starts with `requests = { index = "test-index" }` and inherits that definition. Running `uv add --package child --index test-index=https://pypi.org/simple flask` writes a second definition with that name into the child. The existing `requests` source entry still names `test-index`, and the lockfile can now select PyPI for it.

A same-name index added to a workspace member can retarget an existing dependency’s registry. astral-sh/uv#17455 discusses this exact interaction and leaves it in place. The other related work covers workspace index lookup or different ways `uv add` edits indexes.

## Draft response

`uv add --package child` saves the supplied index in the member’s `pyproject.toml`. Named source pins look in that file before falling back to the workspace root, so reusing `test-index` redirects the existing `requests` pin to PyPI. The source entry itself stays the same. The silent change to an existing pin is a bug in `uv add`’s handling of the name collision.

Use a distinct name for the new index, for example `uv add --package child --index flask-index=https://pypi.org/simple flask`. That lets `requests` keep using the workspace’s `test-index` on TestPyPI.

## Classification

Adding one dependency can silently change the registry used by an existing source pin in the targeted workspace member. The checkout confirms that `uv add` writes the CLI index into the member’s `pyproject.toml` and that named source lookup prefers the member over the workspace root. The related work covers lookup, documentation, or other index-writing cases. No duplicate or prior fix for this collision was found.

The member-first rule is intentional for indexes declared in both files. The issue is that the add command creates a shadowing declaration as a side effect of adding another dependency, changing the meaning of a pin already in the member.

## Related

- astral-sh/uv#17455 (merged) — The review explicitly references astral-sh/uv#17610 and explains that `uv add` copies the index into the member and source pins look in the member before the root. The PR shipped lookup by name in uv 0.12.5 and left the `name=URL` collision behavior in place.
- astral-sh/uv#17736 (open) — The proposed docs explain that a member’s named source can look up an index in the workspace root. The PR changes documentation and leaves `uv add` index writes as they are.
- astral-sh/uv#19758 (open) — The same command can break an existing source pin when a new name matches a URL already in the same file. In that case the old name becomes undeclared. Here the shared name remains valid and resolves to a different URL.
- astral-sh/uv#20678 (open) — It reports the same write into a member’s `pyproject.toml`, with the failure occurring when later resolution needs to search an implicit index. This report concerns a dependency already pinned to a named index.
- astral-sh/uv#20922 (open) — The proposed fix for astral-sh/uv#20678 makes unpinned dependencies search member indexes. Its test and implementation target index discovery, while the reported source pin already finds the member index.

## Supporting evidence

- `crates/uv-project-commands/src/add.rs:575` selects a single named CLI index as the source for the new requirements. The project edit uses the target member’s TOML, inserts the index at line 761, and writes the result before locking at line 768.
- `PyProjectTomlMut::add_index` in `crates/uv-project-edit/src/lib.rs:300` checks for matching index entries in the document being edited. An index declared only in the workspace root is outside that edit.
- `ProjectIndexes::declared` in `crates/uv-distribution/src/metadata/lowering.rs:73` yields member indexes before the root’s. `registry_source` at line 827 checks CLI indexes first for the running command and then matches declared indexes by name. A later lock without the flag still sees the new member entry first.
- `lock_repeat_named_index_member` in `crates/uv/tests/lock/lock.rs:31265` asserts that a member’s same-name definition wins when both definitions are present. The test starts with both definitions already declared. A focused follow-up would exercise the transition from an inherited pin through `uv add --package` and check the existing package’s locked registry.

The behavior was traced in the checkout and compared with the existing test. The reporter’s script was treated as report evidence.

## Search scope

Used authenticated GitHub CLI queries across open and closed issues for `uv add --index`, `workspace member`, `tool.uv.sources`, `test-index`, and uv 0.9.26. Searched separately for lockfile registry changes and existing pins, then for named-index inheritance, precedence, shadowing, and overwrites without the example packages. The PR search endpoint was rate-limited, so PR coverage used authenticated open, closed, and merged listings spanning the report and later releases, merged-commit searches, and direct inspection of linked PRs and review comments. Ruled out astral-sh/uv#12483 because its index is unnamed and affects general index priority, astral-sh/uv#11804 and astral-sh/uv#11824 because they address duplicate declarations within one file, and astral-sh/uv#19759 and astral-sh/uv#19818 because they address a stale index format after a same-file URL update.
