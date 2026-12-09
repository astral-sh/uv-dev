# Preserve explicit boolean environment values during settings resolution

Issue: astral-sh/uv#23665

Classification: duplicate

## Summary

With `no-sources = true` in `uv.toml`, `UV_NO_SOURCES=false uv sync` still ignores `[tool.uv.sources]`. The report asks uv to distinguish explicit boolean environment values from unset variables, so those values can override configuration and saved tool options without overriding explicit CLI flags or package-specific selections. The checkout confirms the `uv sync` bug, and the already-open astral-sh/uv-dev#2497 covers the same failure and broader precedence rules.

## Draft response

You're right: `UV_NO_SOURCES=false` should override `no-sources = true` in `uv.toml`. uv currently treats that `false` as if the variable were unset, so the file setting still wins. Please follow astral-sh/uv-dev#2497 for the proposed fix. In the meantime, set `no-sources = false` in the active configuration to have `uv sync` use your sources.

## Classification

This is a duplicate of an existing public PR, not merely an issue with a follow-up implementation. The PR opened on October 8, 2026, before the issue opened on December 9, 2026, and is still open. Its diff covers the exact `uv sync` case, CLI and package-specific precedence, and boolean overrides of saved tool options on `uv tool upgrade`. The underlying behavior violates documented precedence, but there is no evidence that this failure is a regression of a previously merged fix.

## Related

- astral-sh/uv-dev#2497 (open) — The pre-existing PR reproduces `UV_NO_SOURCES=false` against `no-sources = true` and proposes preserving explicit boolean values without losing CLI or package-specific precedence. It also tests `UV_NO_BINARY=false` against saved tool options on upgrade.
- astral-sh/uv#14720 (open) — The maintainer's umbrella issue for moving environment parsing into `EnvironmentOptions` explains why some variables need semantics Clap cannot express. It does not track the `UV_NO_SOURCES=false` failure or the saved-option precedence change.
- astral-sh/uv#22468 (open) — Covers the same tool-receipt layer, but asks current filesystem configuration to replace a stored `exclude-newer` value. A maintainer explains that retaining install-time options on upgrade is intentional; that is distinct from honoring an explicit environment override.
- astral-sh/uv#14910 (merged) — Added `--no-sources-package`, the package-scoped behavior the proposed fix needs to retain. It introduced the selection feature; it did not fix explicit `false` being lost against configuration.

## Supporting evidence

- `docs/concepts/configuration-files.md:66` documents CLI settings taking precedence over environment variables, which take precedence over persistent configuration.
- `crates/uv-cli/src/lib.rs:6662` binds `UV_NO_SOURCES` to a boolean CLI argument. `crates/uv-cli/src/settings.rs:1835` routes `uv sync` through resolver-installer settings, and `crates/uv-cli/src/options.rs:762` maps a false argument to `None`. The resulting merge at `crates/uv-cli/src/settings.rs:4443` lets the configured `Some(true)` win. `crates/uv-settings/src/resolved.rs:249` and `crates/uv-configuration/src/sources.rs:19` turn that value into the policy that ignores all sources.
- `crates/uv-tool-commands/src/upgrade.rs:338` puts incoming options before saved options and filesystem settings. The linked PR includes a tool-upgrade test for an explicit environment value displacing the receipt without changing what happens when the variable is unset. No test was run in this triage; the finding is based on the checkout and the PR diff.

## Search scope

Searched open and closed astral-sh/uv issues and open, closed, and merged pull requests with authenticated `gh`. Literal queries covered `UV_NO_SOURCES`, `UV_NO_SOURCES=false`, `no-sources` with `uv sync`, and `UV_NO_SOURCES_PACKAGE` / `no-sources-package`. Separate conceptual and fix-oriented queries covered environment/config precedence, explicit `false` versus unset, boolean CLI flags, `EnvironmentOptions`, and `uv tool upgrade` receipts. Search results were supplemented with direct PR listings and linked timelines and reviews.

Ruled out astral-sh/uv#11632, which asks to replace source definitions rather than toggle use of existing ones; astral-sh/uv#15190 and astral-sh/uv#15234, which concern reuse of an existing editable install after a CLI flag was already applied; and astral-sh/uv#21807 and astral-sh/uv#21805, which concern precedence between two TLS environment variables, not an environment value overriding configuration. The linked PR is the only exact match found.
