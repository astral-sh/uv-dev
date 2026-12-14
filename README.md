# Stabilize rejection of timezone-less exclude-newer configuration

Issue: astral-sh/uv#23807

Classification: bug

## Summary

The issue asks uv to reject timezone-less dates in persistent `exclude-newer` configuration by default, rather than only behind the preview proposed in astral-sh/uv#23661. Today those values can produce different cutoff timestamps across machines. The warning and opt-in preview are earlier migration steps; neither restores the default behavior requested here. Command-line dates are intentionally out of scope.

## Draft response

The same `exclude-newer` configuration should give you the same cutoff on every machine. A date without a timezone currently uses the machine’s local timezone, so a lockfile that works locally can fail `uv lock --check` in CI. astral-sh/uv#23661 tracks opt-in rejection; this issue tracks making it the default for configuration files without changing command-line date support. In the meantime, replace date-only config values with timestamps that specify the intended cutoff using `Z` or an explicit UTC offset.

## Classification

This restores a correctness guarantee: a date-based cutoff in shared configuration should not depend on the host timezone. Persistent settings previously rejected date-only input, but the parser change shipped in uv 0.9.17 allowed it through the shared command-line parser. The checkout still does so. The issue is therefore a bug even though the requested remedy is phrased as stabilization.

This is not a duplicate of astral-sh/uv#23661, which is scoped to opt-in enforcement under `local-date-exclude-newer` and is assigned to the v0.14.0 milestone. Default enforcement is tracked here under the v0.15.0 milestone. These are tracking milestones, not release guarantees. astral-sh/uv#6820 documents the regression and its effects under an older parser-refactoring issue, but is not the tracker for the compatibility rollout or for removing the preview gate.

## Related

- astral-sh/uv#23661 (open issue) — Tracks opt-in deserialization rejection behind `local-date-exclude-newer`, with a compatibility warning otherwise. It leaves CLI dates accepted and does not make rejection the default.
- astral-sh/uv-dev#881 (open pull request) — Proposes the preceding compatibility warning and suggests an equivalent explicit timestamp while continuing to accept the local date. It does not reject the value.
- astral-sh/uv#6820 (open issue) — An earlier parser-separation issue with concrete reports of timezone-dependent cutoffs and `uv lock --check` failure. A maintainer confirms that persistent configuration accidentally regained local-date support and that local dates are intended for the CLI.
- astral-sh/uv#16814 (merged pull request) — Added relative durations in uv 0.9.17 and routed persistent string values through the same parser as command-line values, reintroducing machine-local date interpretation in settings.
- astral-sh/uv#13704 (closed issue) — Shows that uv 0.7.8 rejected date-only TOML input while its documentation said otherwise. Maintainers clarified that CLI dates were supported, not persistent date-only values.
- astral-sh/uv#13706 (merged pull request) — Fixed the documentation discrepancy in astral-sh/uv#13704 and recorded why configuration needed a full timestamp. This was a documentation fix, not a parser change.

## Supporting Evidence

- In `crates/uv-distribution-types/src/exclude_newer.rs:132`, Serde sends string cutoffs through `FromStr`. At `crates/uv-distribution-types/src/exclude_newer.rs:219`, the civil-date branch computes the start of the following day in `TimeZone::system()` and converts that to an absolute timestamp. Different system timezones can therefore yield different cutoffs from identical TOML.
- `crates/uv-settings/src/settings.rs:1160` documents explicit timestamps and durations for the setting. `crates/uv-cli/src/lib.rs:6771` separately documents system-local dates for the CLI. The history in astral-sh/uv#8553 also records the decision not to broaden the persistent input format to local dates.
- The maintainer report in astral-sh/uv#6820 and the parser diff in astral-sh/uv#16814 corroborate the mechanism. The uv 0.9.17 release notes list astral-sh/uv#16814; the issue itself does not supply an affected version or a new reproduction.

## Search Scope

Queried authenticated GitHub issues and pull requests across open, closed, and merged states using the literal setting, “timezone-less,” “date-only,” the preview identifier, and the historical timestamp error. Conceptual searches covered local dates, UTC/RFC 3339 timestamps, lockfile reproducibility, and breaking configuration changes. Fix-oriented searches covered warnings, preview, stabilization, and merged parser changes. Supplemented the search index with native pull-request listings, milestone checks, and direct inspection of discussions, linked changes, and the uv 0.9.17 release notes.

astral-sh/uv#18922 and its linked pull requests astral-sh/uv#18923 and astral-sh/uv#23469 concern whether a command should fail after a value has already failed to parse, not whether a date currently accepted by the parser should be rejected. astral-sh/uv#17070 and its fix astral-sh/uv#17071 concern a timezone-sensitive test assertion, not validation of persistent settings. No existing item identifies the same default-enforcement step.
