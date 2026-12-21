# Support `--update-baseline` in `uv check`

Issue astral-sh/uv#24164

Classification **enhancement**

## Summary

The reporter uses `[tool.ty]` with `baseline = "ty-baseline.json"` to adopt type checking in existing workspaces. With uv 0.14.0 and ty 1.5.0, they report that `uv check --preview-features=check-command --all-packages` suppresses diagnostics recorded in the baseline. Appending `--update-baseline` produces `error: unexpected argument '--update-baseline' found`. They want to create or refresh that file after fixing errors or upgrading ty, using the same workspace environment and checked paths.

At the project workspace root, plain `uv run ty check --update-baseline` selects the root project for syncing, which can leave other members that are outside its dependency graph uninstalled. The reporter observed unresolved-import diagnostics from this invocation and uses `uv run --all-packages ty check --update-baseline` to sync the full workspace. Direct ty still selects the files it checks.

The closest precedents are the dedicated `--fix` flag and the workspace target-selection changes. The open discussions cover output formatting, custom ty configuration, and alternative checkers.

## Draft response

`uv check` uses the baseline configured in `[tool.ty]`. To update it today, run `uv run --all-packages ty check --update-baseline` from the workspace root. Use the same ty version and pass explicit paths or exclusions if ty’s file discovery differs from your `uv check` invocation.

A dedicated flag would let you update the baseline with the environment and targets `uv check` already selects. We’d need to decide how that operation fits the checker interface discussed in astral-sh/uv#22941.

## Classification

The request adds a write operation to the experimental `uv check` command. Ty 1.5.0 documents baseline updates through `ty check`, and both uv 0.14.0 and the checkout lack the `--update-baseline` option. The report’s root-only sync is consistent with documented `uv run` behavior, and no earlier item tracks writing the baseline with `uv check`’s selection.

## Maintainer status

A maintainer declined the proposed implementation PR with an `--all-packages` test because the team has yet to agree on the design for baseline updates.

## Related

- astral-sh/uv#20793 (PR, merged), Add `--fix` to `uv check`. Adds a dedicated uv flag that invokes ty’s safe fixes through the existing check path, with coverage for `--all-packages`. It is a precedent for an explicit operation that changes files. Baseline generation is a separate operation.
- astral-sh/uv#20628 (PR, merged), Add `--package` and `--all-packages` to `uv check`. Adds workspace member selection and supplies ty with explicit paths, including members outside the workspace root. It establishes the target selection the baseline write would reuse.
- astral-sh/uv#21555 (PR, merged), Respect ty exclusions in `uv check`. Shows how file selection affects parity even in the same environment. Automatically selected virtual workspace members respect ty exclusions, while explicit `--all-packages` selection checks each member.
- astral-sh/uv#19985 (issue, open), Add --output-format= to check subcommand. Tracks diagnostic output formats. A maintainer explained that arbitrary arguments after `--` are unsuitable because `uv check` may invoke multiple tools.
- astral-sh/uv#19791 (issue, open), Allow users to specify a custom ty configuration file when running `uv check`. Requests a targeted way to choose the ty configuration file read by each pre-commit run. This report asks to write the baseline named in the active configuration.
- astral-sh/uv#22941 (issue, open), Allow customizing the type checker used in `uv check`. Discusses how alternative checkers would receive workspace targets, the environment, and operations such as `--fix`. The Pyrefly prototype in astral-sh/uv#23309 focuses on selecting a checker and mapping those inputs.

## Evidence

- The uv 0.14.0 CLI defines `--all-packages` and `--fix`. Its ty adapter calls `ty check` with uv’s target paths, exclusions, and selected environment. Both the tag and the checkout lack an update-baseline argument. [CLI options](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-cli/src/lib.rs#L4594) · [ty invocation](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-project-commands/src/check/ty.rs#L154)
- The ty 1.5.0 reference documents the `baseline` setting and `ty check --update-baseline` for creating or updating the configured JSON file. The reference marks diagnostic baselines as preview. [Baseline configuration](https://github.com/astral-sh/ty/blob/1.5.0/docs/reference/configuration.md#baseline) · [Update flag](https://github.com/astral-sh/ty/blob/1.5.0/docs/reference/cli.md#ty-check--update-baseline)
- The workspace guide documents that `uv run` operates on the workspace root by default. With `uv check --all-packages`, uv selects all workspace member paths for checking in addition to syncing their packages. [Workspace guide](https://github.com/astral-sh/uv/blob/0.14.0/docs/concepts/projects/workspaces.md#L57) · [Check target selection](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-project-commands/src/check.rs#L213)

## Search scope

Searched open and closed astral-sh/uv issues for the exact flag, parser error, and baseline filename, then for diagnostic suppression, baseline creation and refresh, workspace import resolution, package selection, and checker argument forwarding. Used authenticated repository listings to search open, closed, and merged PR titles and bodies back to January 2026 after the PR search index failed to surface known PRs. Checked release-specific fixes and followed maintainer references. Ruled out astral-sh/uv#21720 because its diagnostic mismatch involved Python-version precedence and was fixed in ty 0.0.82, and astral-sh/uv#23482 because it changed the default ty version range.
