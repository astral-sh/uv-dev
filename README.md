# Stabilize rejection of timezone-less exclude-newer configuration

Issue: astral-sh/uv#23807

Classification: bug

## Summary

The issue asks uv to reject timezone-less dates in persistent `exclude-newer` configuration by default, rather than only behind the preview proposed in astral-sh/uv#23661. In uv 0.13.12, the same date-only setting is accepted without a warning and produces different lockfile cutoffs under different timezones. Command-line dates are intentionally out of scope.

## Draft response

We reproduced the cross-timezone `uv lock --check` failure with uv 0.13.12. The fix rejects local dates from configuration without changing command-line date support. To migrate a date-only setting, replace it with an explicit timestamp using `Z` or a UTC offset. For example, `2024-01-02T08:00:00Z` preserves the cutoff that `2024-01-01` produced in Los Angeles.

## Classification

This is a correctness bug even though the requested remedy is phrased as stabilization: shared configuration should not pick a cutoff based on the host timezone. The version comparison confirms that uv 0.9.16 rejected the setting during parsing and uv 0.9.17 accepted it. Configuration rejection and command failure are distinct: uv 0.9.16 warned and continued for `pyproject.toml`, but exited with a parse error for `uv.toml`.

This is not a duplicate of astral-sh/uv#23661, which is scoped to opt-in enforcement under `local-date-exclude-newer` and is assigned to the v0.14.0 milestone. Default enforcement is tracked here under the v0.15.0 milestone. These are tracking milestones, not release guarantees. astral-sh/uv#6820 documents the regression and its effects under an older parser-refactoring issue, but is not the tracker for the compatibility rollout or for removing the preview gate.

## Reproduction

**Outcome: reproducible.** The issue itself supplies no commands, platform, or versions. This reproduction exercises the date-only configuration described in astral-sh/uv#23661 and the lock check failure reported in astral-sh/uv#6820, without needing its package-specific settings or a package index. Tested on Ubuntu 24.04, Linux x86_64, with uv 0.13.12 on `PATH` and CPython 3.12.3 at `/usr/bin/python3`. The fixture, cache, home, and configuration directories were isolated under `/tmp`.

```sh
scratch=$(mktemp -d) && cd "$scratch" || exit 1
mkdir -p home config cache data tmp
cat > pyproject.toml <<'EOF'
[project]
name = "cutoff-demo"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = []

[tool.uv]
exclude-newer = "2024-01-01"
EOF
run_uv() {
  timezone=$1
  shift
  env -i PATH="$PATH" HOME="$scratch/home" XDG_CONFIG_HOME="$scratch/config" \
    XDG_CACHE_HOME="$scratch/cache" XDG_DATA_HOME="$scratch/data" \
    TMPDIR="$scratch/tmp" TZ="$timezone" uv "$@"
}
run_uv America/Los_Angeles lock --offline --python /usr/bin/python3
run_uv America/Los_Angeles lock --offline --check --python /usr/bin/python3
run_uv UTC lock --offline --check --python /usr/bin/python3
```

- The first command succeeds without a warning and writes `exclude-newer = "2024-01-02T08:00:00Z"` to `uv.lock`. The check with the same timezone succeeds. The UTC check exits 1 and says the lockfile needs an update because the cutoff changed to `2024-01-02T00:00:00Z`. A fresh lock in UTC writes that earlier cutoff.
- With `exclude-newer = "2024-01-02T00:00:00Z"` instead, a fresh Los Angeles lock and UTC check both succeed. With no config cutoff, the date-only CLI argument `--exclude-newer 2024-01-01` still succeeds, as intended.
- In a separate fixture with `exclude-newer = "2024-01-01"` in `uv.toml`, uv 0.13.12 also accepts the date without a warning and writes the Los Angeles cutoff. The proposed `local-date-exclude-newer` preview is unknown to this binary, so preview enforcement was not tested.
- Repeated `lock` in Los Angeles with binaries extracted from the published uv 0.9.16 and 0.9.17 wheels. In 0.9.16, `pyproject.toml` produces a missing-time-component warning, exits 0, and writes no cutoff; `uv.toml` produces a parse error and exits 2. In 0.9.17 both succeed without a warning and write `2024-01-02T08:00:00Z`.

The parent regression also reproduced the timezone-dependent lock check using a package-specific override in `[tool.uv.exclude-newer-package]`, without a global cutoff. The neighboring test `lock_reuses_newer_exclude_newer_timestamp` in `crates/uv/tests/lock/lock.rs` checks that introducing a stricter explicit cutoff invalidates a lock; it does not parse a local date from TOML. `compile_exclude_newer` in `crates/uv/tests/pip_compile/pip_compile.rs` checks intentional support for date-only command-line arguments.

## Fix

**Outcome: fixed.** `crates/uv-distribution-types/src/exclude_newer.rs` now rejects local dates and datetimes in both Serde string readers before they can reach the system-timezone conversion. The diagnostic points to an explicit UTC offset or `Z`. This covers the global setting and package and index overrides while keeping command-line local dates, explicit timestamps, relative durations, and disabled cutoffs supported.

All three parent tests from astral-sh/uv-dev#3451 passed with the original behavior and failed after their expectations were corrected, before the parser change. The updated tests in `crates/uv/tests/lock/lock.rs` verify that `pyproject.toml` settings discovery warns and leaves the invalid cutoffs out of the lockfile, so the check succeeds across timezones. Invalid `uv.toml` still stops the command with exit code 2 and does not create a lockfile. The neighboring proxy policy fixture now uses an explicit timestamp and still tests the same cutoff policy; the relative-cutoff diagnostics no longer suggest local dates in TOML.

- Seven focused debug integration tests passed across the `lock`, `lock_scenarios`, and `it` targets, including the three parent regressions, explicit cutoff checks, disabled configuration, relative-cutoff diagnostics, and `proxy_index_add_preserves_upstream_policy`.
- Offline debug-binary round trips confirmed that date-only CLI cutoffs serialize as explicit global and package timestamps that TOML can read in another timezone. Global and package relative durations also write a lockfile that passes `--check` unchanged in another timezone.
- A standalone `uv.toml` with a date-only `[[index]]` cutoff was accepted before the fix; the fixed debug binary reports the configuration error and exits 2 without writing a lockfile.
- `cargo +stable fmt --all` and `git diff --check` passed. The tracked generated JSON schema was not regenerated because changes are limited to Rust production and integration-test files.

## Related

- astral-sh/uv-dev#3451 (parent pull request) — Reproduces acceptance of local dates in `pyproject.toml`, `uv.toml`, and package overrides. The fix updates all three tests to assert rejection.
- astral-sh/uv#23661 (open issue) — Tracks opt-in deserialization rejection behind `local-date-exclude-newer`, with a compatibility warning otherwise. It leaves CLI dates accepted and does not make rejection the default.
- astral-sh/uv-dev#881 (open pull request) — Proposes the preceding compatibility warning and suggests an equivalent explicit timestamp while continuing to accept the local date. It does not reject the value.
- astral-sh/uv#6820 (open issue) — An earlier parser-separation issue with concrete reports of timezone-dependent cutoffs and `uv lock --check` failure. A maintainer confirms that persistent configuration accidentally regained local-date support and that local dates are intended for the CLI.
- astral-sh/uv#16814 (merged pull request) — Added relative durations in uv 0.9.17 and routed persistent string values through the same parser as command-line values, reintroducing machine-local date interpretation in settings.
- astral-sh/uv#13704 (closed issue) — Shows that uv 0.7.8 rejected date-only TOML input while its documentation said otherwise. Maintainers clarified that CLI dates were supported, not persistent date-only values.
- astral-sh/uv#13706 (merged pull request) — Fixed the documentation discrepancy in astral-sh/uv#13704 and recorded why configuration needed a full timestamp. This was a documentation fix, not a parser change.

## Supporting Evidence

- Before the fix, both Serde string readers in `crates/uv-distribution-types/src/exclude_newer.rs` used `FromStr`, which computes the start of the following day in `TimeZone::system()` for local dates. This explains the two cutoffs observed from identical TOML. The lockfile writer itself emits explicit timestamps and duration fields, so the fix does not need a lockfile format change.
- `crates/uv-settings/src/settings.rs:1160` documents explicit timestamps and durations for the setting. `crates/uv-cli/src/lib.rs:6771` separately documents system-local dates for the CLI. The history in astral-sh/uv#8553 also records the decision not to broaden the persistent input format to local dates.
- The uv 0.9.17 release notes list astral-sh/uv#16814. Its diff shows that TOML string values began using the same `FromStr` entry point as command-line dates, consistent with the observed change between uv 0.9.16 and uv 0.9.17.

## Search Scope

Queried authenticated GitHub issues and pull requests across open, closed, and merged states using the literal setting, “timezone-less,” “date-only,” the preview identifier, and the historical timestamp error. Conceptual searches covered local dates, UTC/RFC 3339 timestamps, lockfile reproducibility, and breaking configuration changes. Fix-oriented searches covered warnings, preview, stabilization, and merged parser changes. Supplemented the search index with native pull-request listings, milestone checks, and direct inspection of discussions, linked changes, and the uv 0.9.17 release notes.

astral-sh/uv#18922 and its linked pull requests astral-sh/uv#18923 and astral-sh/uv#23469 concern whether a command should fail after a value has already failed to parse, not whether a date currently accepted by the parser should be rejected. astral-sh/uv#17070 and its fix astral-sh/uv#17071 concern a timezone-sensitive test assertion, not validation of persistent settings. No existing item identifies the same default-enforcement step.

Pull request: https://github.com/astral-sh/uv-dev/pull/3452
