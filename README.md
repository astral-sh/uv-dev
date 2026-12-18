# Drop support for ambiguous relative paths in `--index` and `--default-index`

Issue: astral-sh/uv#24067

Classification: enhancement

## Summary

The reporter shows how `--index test-index` can use a local directory instead of a configured index with the same name, depending on the working directory. They propose reserving bare names for configured indexes with both `--index` and `--default-index`, requiring explicit relative paths such as `./test-index`, and suggesting that spelling when lookup fails.

uv 0.7.15 introduced the ambiguity warning in astral-sh/uv#14152. The preview from astral-sh/uv#17455 gives configured names precedence and still accepts a matching local directory when the name is unconfigured. Neither change removes the fallback or adds an explicit-path hint to the unknown-name error.

## Draft response

Without `--preview-features index-by-name`, a directory named `test-index` can take precedence over the configured index. The preview gives the configured index precedence when both exist. For a local directory, use `--index ./test-index` or `--default-index ./test-index` today. The follow-up to astral-sh/uv#14152 is to make bare values refer only to configured indexes on both flags and suggest `./test-index` when the name is unknown.

## Classification

The checkout deliberately retains bare relative paths for compatibility and warns about their planned removal. The request completes that deprecation by reserving bare names for configured indexes on both flags and adding an explicit-path hint for unknown names. The earlier fixes covered missing-directory validation, a deprecation warning, and preview name lookup. None implemented that removal.

The issue is assigned to the v0.15.0 milestone.

## Related

- astral-sh/uv#17455 (merged pull request), Support referencing indexes by name via `--index` and `--default-index`. Implemented lookup for both flags. Preview gives configured names precedence over matching paths and reports an unknown name when no matching path exists. It still accepts a matching directory with a warning when the name is unconfigured.
- astral-sh/uv#14152 (merged pull request), Require disambiguated relative paths for `--index`. Added the deprecation warning released in uv 0.7.15 on June 25, 2025. It continued accepting ambiguous path values and told users how to prefix them.
- astral-sh/uv#13921 (closed issue), Improve error for `--index <name>` when a name of an existing index is used. Maintainers discussed requiring `./` to distinguish paths from names. The issue closed when astral-sh/uv#14152 shipped the warning and left enforcement for a follow-up.
- astral-sh/uv#13974 (open issue), Add support for requesting indexes with `--index <name>`. Tracks looking up configured indexes by name, including for `uv add` and `uv tool install`. Its discussion and preview implementation cover that capability. This issue asks to remove the remaining path fallback and add a migration hint.
- astral-sh/uv#13874 (closed issue), `uv add --index <name>` assumes a path in the local directory as the index?. A maintainer identified the same name collision. The reported failure centered on `uv add` silently falling back to PyPI and recording a nonexistent local index, which astral-sh/uv#13917 fixed.
- astral-sh/uv#13917 (merged pull request), Check if relative URL is valid directory before treating as index. Made `uv add` reject a missing local index directory, producing the error that prompted astral-sh/uv#13921. Existing directories remained valid bare paths.

## Supporting evidence

- `crates/uv-cli/src/lib.rs:1167` checks whether a path matching the bare name exists. Without preview, a matching path bypasses name lookup. With preview, lookup comes first. The code emits `Could not find an index named` when preview is enabled and neither lookup nor the path succeeds. Both flags use the same parser and resolver (`crates/uv-cli/src/lib.rs:1225`).
- `crates/uv/tests/sync/show_settings.rs:3753` has a snapshot for an existing directory and a configured index with the same name. It exercises directory precedence and the warning without preview, then configured-name precedence with preview. The preview snapshot at `crates/uv/tests/sync/show_settings.rs:3698` shows the unknown-name error without a path hint. `docs/concepts/indexes.md:53` documents the preview precedence.
- The uv 0.7.15 release notes record the warning. The implementation and release history show that the fallback survived both the diagnostic change and the later preview. astral-sh/uv#14152

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with authenticated gh. Literal searches used `test-index`, both flag names, `index-by-name`, the disambiguation warning, `Directory not found for index`, and `Could not find an index named`. Conceptual searches covered configured names versus matching directories, path fallback, relative index syntax, unknown-name diagnostics, deprecation, and the `area:error-messages` label. Checked the 0.7.15 release notes, merged commits, and linked discussions. Some pull request text queries hit API rate limits, so I also checked pull request listings and searched merge commits. Ruled out astral-sh/uv#17610 because it concerns a workspace member overwriting an index definition, astral-sh/uv#20740 because it changes the base directory for explicit paths, and astral-sh/uv#23953 because it handles Windows drive-relative paths.
