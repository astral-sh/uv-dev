# Malware check: an OSV lookup error stops `uv run` in an already-synced environment

Issue: astral-sh/uv#23537

Classification: enhancement

## Summary

On uv 0.13.12 (released December 1, 2026), the reporter enables the preview malware check after syncing a project. With an unreachable OSV endpoint, `uv run` exits with code 2 before starting the requested command, even though nothing needs installing. With `--offline`, it fails locally instead of contacting OSV. The reporter proposes a warning-only lookup-error policy or skipping the check with a warning for no-op or offline syncs.

The original implementation intentionally made OSV errors fatal. Related work covers the check's configuration, checking locked tools before cache reuse, and the separate `uv audit` command's offline policy, but none tracks the requested change to project sync.

A maintainer tentatively favors handling `--offline` in the automatic malware check so a blocked OSV lookup does not stop `uv run`. Offline mode already prevents network access; the open question is what the check should do in that mode. No decision was made about warnings, online lookup failures, or no-op syncs generally.

## Draft response

When the preview malware check is enabled, `uv run` checks the locked dependencies during sync even if nothing needs installing. A failed OSV lookup is intentionally fatal in preview. `--offline` prevents network access, but it doesn't skip the check, so the blocked lookup still stops the run.

For commands where you intend to skip the check, `UV_MALWARE_CHECK=0` is the current workaround; you can leave it enabled on install steps. If you only want to avoid the retry delay, `UV_HTTP_RETRIES=0` disables HTTP retries for that invocation, but the lookup error is still fatal. The open design question is whether failed lookups should have a warning mode or whether no-op or offline syncs should skip the check with a warning.

## Classification

This is an enhancement: warning on a failed lookup or skipping the check on a no-op or offline sync would change the intentional preview policy. The original merged implementation tests for a fatal OSV error, and the 0.13.12 source explicitly checks the no-op branch and propagates lookup errors. Offline networking is honored. There is no evidence of a previously shipped fix regressing or a prior item tracking the same policy change.

## Related

- astral-sh/uv#18936 (merged) — Reject locked malware installations. Introduced the opt-in project-sync check, including coverage for `uv run` and a test requiring exit code 2 on an OSV service error. Earlier review discussion considered warnings, but that policy did not ship in this PR.
- astral-sh/uv#18781 (closed) — Reject locked malware installations. Tracks rejecting known malware in locked dependencies, not what to do when an OSV lookup cannot complete.
- astral-sh/uv#22114 (merged) — Hide the `--offline` flag for uv audit. Responds to the same OSV offline cache-miss diagnostic, but makes standalone project and tool audits fail early with a clearer message; it does not govern automatic checks during `uv run`.
- astral-sh/uv#20301 (merged) — Check locked tools for malware before cache reuse. Adds a malware preflight even when `uv check` can reuse a locked tool environment; it does not address no-op project sync or OSV failure policy.
- astral-sh/uv#20587 (merged) — Add audit malware-check configuration settings. Adds enablement and endpoint settings, not a warning-only or skip-on-error policy.

## Supporting Evidence

- The 0.13.12 tag and the checkout both call `maybe_check_malware` before returning from `installation_plan.is_noop` (`crates/uv-environment-operations/src/sync.rs:248`). The check propagates OSV errors by design during preview (`crates/uv-environment-operations/src/malware.rs:199`); `sync_malware_check_network_error` asserts exit code 2 (`crates/uv/tests/sync/sync.rs:18875`).
- The OSV batch lookup uses the shared HTTP client (`crates/uv-audit/src/service/osv.rs:343`). `--offline` installs middleware that blocks the request (`crates/uv-client/src/base_client.rs:758`). `UV_HTTP_RETRIES` feeds the same client via the global settings (`crates/uv-settings/src/lib.rs:940`, `crates/uv/src/lib.rs:70`); zero disables retry middleware (`crates/uv-client/src/base_client.rs:714`), not the malware check. `UV_MALWARE_CHECK=0` overrides the configured enablement (`crates/uv-settings/src/settings.rs:3054`).

## Search Scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh`. Literal searches covered the OSV error, `querybatch`, retry and offline cache-miss fragments, and the reported setting and environment variable. Separate conceptual and fix-oriented searches covered already-synced/no-op runs, offline audit and sync, fail-open and warning-only behavior, retry configuration, and `area:uv-audit`. Reviewed PR listings, linked discussions and reviews, and the 0.13.12 source. Ruled out astral-sh/uv#19876 (a withdrawn TLS trust report), astral-sh/uv#19038 (positive lookup caching, not an offline or failure-policy fix), and astral-sh/uv#19496 (an unmerged proposal about malformed advisory records, not transport or offline errors).
