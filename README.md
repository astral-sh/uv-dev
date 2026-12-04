# uv add moves an end-of-line dependency comment when appending without a trailing comma

Issue: astral-sh/uv#23556

Classification: bug

## Summary

When the final entry in `[project].dependencies` has an inline comment but no trailing comma, `uv add` can move the comment to the preceding dependency while appending a new one. In the reported example, `uv add --frozen sniffio` succeeds but moves `# needed for config` from `iniconfig` to `idna`. The comment should stay with `iniconfig`.

## Classification

Bug: the edit associates a user-authored comment with the wrong dependency. The related fix in astral-sh/uv#21008 concerns updating an existing requirement, not appending a new one. Prior triage observed the append bug both before and after that fix; there is no evidence that the fix introduced it.

## Reproduction

**Reproducible.** The installed uv 0.13.12 (`x86_64-unknown-linux-gnu`) with CPython 3.12.3 on Linux x86-64 produces the reported edit. The reporter used uv 0.13.13 and CPython 3.12.13 on macOS 27.3 arm64.

In a standalone temporary directory with no lockfile, write this `pyproject.toml`:

```toml
[project]
name = "comment-repro"
version = "0.1.0"
requires-python = ">=3.9"
dependencies = [
    "idna",
    "iniconfig"  # needed for config
]
```

Run the following, with `scratch` set to the temporary directory containing the isolated cache. The verification also used a temporary home directory and disabled network access and Python downloads for uv.

```sh
UV_CACHE_DIR="$scratch/cache" UV_NO_CONFIG=1 UV_OFFLINE=1 UV_PYTHON_DOWNLOADS=never uv add --frozen --verbose sniffio
```

The command exits 0 and writes:

```toml
dependencies = [
    "idna",  # needed for config
    "iniconfig",
    "sniffio",
]
```

Both controls from the report pass: adding a comma immediately after `"iniconfig"` before appending `sniffio` keeps the comment on `iniconfig`, and starting from the original fixture and adding `anyio` instead also keeps the comment there. Adding the comma before running `uv add` is a verified workaround. A separate control, `uv add --frozen --optional=typing 'narwhals>=1.42'`, also kept the comment on the final comma-less optional requirement it updated from `narwhals>=1.42.0`.

### Existing test coverage

In `crates/uv/tests/project/edit.rs`:

- `add_preserves_end_of_line_comments` asserts that an append keeps the inline comment on a final dependency that already has a comma.
- `add_preserves_end_of_line_comment_on_non_last_deps` asserts that inserting between dependencies keeps the comment on a non-final, comma-terminated dependency.
- `add_preserves_end_of_line_comment_on_updated_optional_dependency` asserts that updating the final optional dependency without a comma keeps its inline comment. None of these tests covers appending after a commented final dependency with no comma.

### Prior evidence and implementation lead

Prior triage recorded the backward comment move in uv 0.12.2, 0.12.4, and 0.13.13, as well as 0.4.25, 0.6.9, and 0.6.10. In 0.4.24 the comment became a separate line before `iniconfig` rather than staying inline. The optional-requirement update failed on 0.12.2 and passed on 0.12.4 and 0.13.13. Those historical binaries were not rerun in this verification.

In `crates/uv-project-edit/src/lib.rs`, the append branch of `add_dependency` transfers the array's trailing decoration before inserting the new entry. The formatter documents that a comment after a comma-less final item is stored in the item's suffix instead. `reformat_array_multiline` checks only the current last item for that special case. This is consistent with the observed difference between appending and updating in place.

## Related

- astral-sh/uv#21006 (closed issue): Same missing-comma trigger and backward comment move, but it updates the final optional dependency rather than appending a new requirement.
- astral-sh/uv#21008 (merged PR): Fixes the final entry's suffix when updating an existing requirement; released in uv 0.12.4. The append case still fails in that release.
- astral-sh/uv#8343 (closed issue): Reported `uv add` displacing comments in `project.dependencies`, including during an append, but the commented entries already had commas.
- astral-sh/uv#8384 (merged PR): Fixes astral-sh/uv#8343 by handling a comma-terminated final entry's comment from the array's trailing decoration. It does not handle the old final entry's suffix during append.
- astral-sh/uv#12333 (closed issue): Inserting between entries moved a non-final dependency's comment onto the inserted dependency. The new report instead appends after the final entry and moves the comment backward.
- astral-sh/uv#12360 (merged PR): Fixes astral-sh/uv#12333 by transferring the next entry's prefix during insertion between entries, not by handling a final entry's suffix during append.

## Search scope

Prior triage searched open and closed issues and open, closed, and merged PRs for `uv add` comment displacement, trailing commas, and formatter changes, and checked linked fixes and release notes. It found no other report tracking this exact append case. It ruled out astral-sh/uv#8982 as another non-final insertion case and astral-sh/uv#23017 because it concerns comments on keys in an outer inline dependency-group table, not array entries.
