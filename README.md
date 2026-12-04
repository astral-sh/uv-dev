# uv add moves an end-of-line dependency comment when appending without a trailing comma

Issue: astral-sh/uv#23556

Classification: bug

## Summary

In `pyproject.toml`, the last entry in `[project]`'s `dependencies` array is `"iniconfig"  # needed for config`, without a trailing comma. `uv add --frozen sniffio` succeeds and appends `sniffio`, but puts the comment on the preceding `idna` entry. The comment should stay with `iniconfig`. Appending with a comma already present, or prepending `anyio` instead, preserves it.

The closest prior report and fix, astral-sh/uv#21006 and astral-sh/uv#21008, cover updating an existing final requirement without a comma. The older `uv add` formatting fixes cover appending after a comma or inserting between entries.

## Draft response

I reproduced this on Linux with uv 0.13.13: appending `sniffio` moves the comment from `iniconfig` to `idna`. The fix in astral-sh/uv#21008 still preserves the comment when updating an existing dependency, but it doesn't cover this append case. This issue tracks that case. For now, put a comma immediately after `"iniconfig"`, then run `uv add`.

## Classification

The edit associates a user-authored comment with the wrong dependency, so this is a bug. The append case fails in uv 0.12.2, 0.12.4, and 0.13.13; the existing-requirement update fails in 0.12.2 but passes in 0.12.4 and 0.13.13. This is not a regression of astral-sh/uv#21008 and no existing issue or PR was found that tracks the same no-comma append case.

## Related

- astral-sh/uv#21006 (closed issue): Same missing-comma trigger and backward comment move, but it updates the final optional dependency rather than appending a new requirement.
- astral-sh/uv#21008 (merged PR): Fixes the final entry's suffix when updating an existing requirement; released in uv 0.12.4. The append case still fails in that release.
- astral-sh/uv#8343 (closed issue): Reported `uv add` displacing comments in `project.dependencies`, including during an append, but the commented entries already had commas.
- astral-sh/uv#8384 (merged PR): Fixes astral-sh/uv#8343 by handling a comma-terminated final entry's comment from the array's trailing decoration. It does not handle the old final entry's suffix during append.
- astral-sh/uv#12333 (closed issue): Inserting between entries moved a non-final dependency's comment onto the inserted dependency. The new report instead appends after the final entry and moves the comment backward.
- astral-sh/uv#12360 (merged PR): Fixes astral-sh/uv#12333 by transferring the next entry's prefix during insertion between entries, not by handling a final entry's suffix during append.

## Supporting evidence

- Reproduced with the official Linux x86-64 binaries in a scratch project using CPython 3.12.3 and `uv add --frozen` offline. On 0.13.13, the reported append fails to preserve the comment, while both controls (a comma before the comment and `anyio` inserted at the front) pass. The original optional-dependency update from astral-sh/uv#21006 passes on 0.13.13.
- The same no-comma append landed the comment on `idna` in uv 0.4.25 and both before and after the middle-insertion fix (0.6.9 and 0.6.10). In uv 0.4.24 it became a separate line before `iniconfig`; it was not preserved inline in that release either.
- In `crates/uv-project-edit/src/lib.rs`, `add_dependency` moves the array's trailing decoration to the new entry's prefix when appending, then inserts the new item before calling `reformat_array_multiline`. Without a comma, the comment is in the old final item's suffix, not in the array's trailing decoration. The formatter's special case checks only the current last item; the other items' suffix comments are folded into their prefixes. This explains why the comment ends up on the preceding line. The nearby tests in `crates/uv/tests/project/edit.rs` cover a comma-terminated append, insertion between entries, and an update of a final item without a comma. A focused regression test for the no-comma append is the next step.

## Search scope

Searched open and closed issues and open, closed, and merged PRs using authenticated `gh`. Literal searches included the comment text, `project.dependencies`, `uv add`, `trailing comma`, and `end-of-line comment`. Broader searches dropped package and platform details and looked for shifted or preserved inline comments and dependency formatting; fix-oriented checks used `toml_edit`, suffix/trailing decoration, formatter identifiers, and release notes. PR keyword search did not surface the known fixes, so PRs were also checked through direct listings and issue-to-PR links. Inspected comments and linked fixes. Ruled out astral-sh/uv#8982 as another non-final insertion case and astral-sh/uv#23017 because it concerns comments on keys in an outer inline dependency-group table, not array entries.
