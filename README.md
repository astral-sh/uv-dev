# Preview rejection of timezone-less exclude-newer configuration

Issue: astral-sh/uv#23661

Classification: duplicate

## Summary

The same date-only `exclude-newer` value in persistent configuration can resolve to different cutoffs on machines in different time zones. astral-sh/uv#6820 already tracks restoring the file-versus-CLI parsing distinction. astral-sh/uv-dev#881 proposes a compatibility warning, not rejection.

The report proposes `local-date-exclude-newer` as an opt-in preview: reject local dates during Serde deserialization when enabled, and otherwise keep accepting them with a warning that suggests both an equivalent explicit timestamp and the opt-in flag. The proposed `--preview-features local-date-exclude-newer` and `UV_PREVIEW_FEATURES=local-date-exclude-newer` must take effect before configuration is read. Date-only command-line arguments would remain valid.

## Draft response

This is the same regression tracked in astral-sh/uv#6820: a date-only cutoff in a config file uses the machine’s time zone, so the same file can produce a different cutoff in CI. astral-sh/uv-dev#881 proposes a warning without changing what’s accepted. Please add your preview rollout proposal to the tracking issue so the warning and enforcement can be discussed together. For now, replace the date in your config file with an RFC 3339 timestamp for the intended cutoff. Date-only CLI arguments are outside the proposed restriction.

## Classification

This is a confirmed regression in persistent parsing, but the open astral-sh/uv#6820 already tracks that same regression, including cross-time-zone lock failures and the intended CLI exception. The new flag and warning text are rollout details for that correction, not a separate parsing policy. The duplicate classification rests on the open tracking issue, not on the warning-only pull request.

## Related

- astral-sh/uv#6820 (open issue) — Tracks separate Serde and CLI parsing. Comments show `uv lock --check` failing when the same persistent `exclude-newer-package` date produced different timestamps locally and in CI; a maintainer confirms that local dates are meant to be CLI-only.
- astral-sh/uv-dev#881 (open pull request) — Adds a compatibility warning and suggests the explicit timestamp for the current cutoff. It still deserializes local dates successfully and does not add the proposed preview switch.
- astral-sh/uv#16814 (merged pull request) — Added relative durations in uv 0.9.17 on December 9, 2025. Its diff shows string deserialization switching from a timestamp type to the CLI-compatible parser, admitting local dates in persistent settings; it is not a fix for that behavior.
- astral-sh/uv#9135 (merged pull request) — Clarified that the persistent `exclude-newer` setting requires a full timestamp rather than a local date. It documents the earlier policy but does not implement preview enforcement.

## Supporting evidence

At checkout `357985f`, `crates/uv-distribution-types/src/exclude_newer.rs:132` delegates string deserialization to `FromStr`. The date-only branch at `crates/uv-distribution-types/src/exclude_newer.rs:219` adds one day and converts using `TimeZone::system()`. This confirms why one shared date can become different absolute cutoffs and why replacing it with midnight UTC on the date as written does not necessarily preserve its cutoff. `docs/concepts/resolution.md:847` distinguishes persistent configuration from local dates on the CLI.

Filesystem settings are loaded at `crates/uv/src/lib.rs:313`, before normal global settings resolution at `crates/uv/src/lib.rs:507`. An opt-in consulted during Serde parsing would therefore need to be available earlier. `crates/uv-settings/src/lib.rs:236` also has a warning path for discovery-time parse errors; whether the rejecting preview should make a given command fail rather than merely reject the setting needs validation at the command level.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with authenticated `gh`, using the exact proposed feature, flag and environment identifiers, `exclude-newer`, Serde/deserialization, and the lock timestamp diagnostic. Broader queries covered local dates, time zones, explicit timestamps and offsets, configuration discovery, compatibility warnings, and inconsistent lockfile cutoffs. Followed issue comments, PR reviews and diffs, and merged commit searches for relative durations, timestamp parsing, and deserialization. Ruled out astral-sh/uv#18922 (already-invalid input ignored after a parse failure), astral-sh/uv#22887 (cutoff table parsing in lockfiles and receipts), and astral-sh/uv#22557 (timezone database dependency scoping, with local conversion retained) as alternate tracking items.
