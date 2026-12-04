# Warn if the selected Python version is vulnerable to eMudhra

Issue: astral-sh/uv#23555

Classification: enhancement

## Summary

The report asks uv to warn after a command selects a Python interpreter that does not explicitly reject the compromised eMudhra intermediate CA keys. It does not identify one command or platform, or ask uv to change which interpreter it selects. The initial warning would not block the command; making it an error is a separate, longer-term idea.

The closest open issues cover new-patch notifications and on-demand interpreter audits. A merged prerelease warning provides a precedent for warning at discovery time, but its trigger is different. The patched CPython builds are already available through uv; availability does not warn about an affected interpreter that is already installed and selected.

## Draft response

uv 0.13.6 added managed builds for the CPython releases that block the compromised intermediates (astral-sh/uv#22938), but that doesn’t warn when a command selects an affected interpreter. I’d start with a non-blocking warning after selection. The next step is to define which builds we can reliably identify as affected, including how to handle fixes backported by system distributors. In the meantime, you can use `uv python upgrade` for managed CPython and update any exact patch pin separately.

## Classification

This is a new security diagnostic at interpreter selection time. The report does not establish incorrect interpreter selection, a failure in uv’s own TLS validation, or a regression in an existing warning. A generic patch-availability notification, an explicitly invoked audit, and a hint about managed prereleases each have different triggers from warning on a selected interpreter affected by this specific advisory. None tracks the same behavior closely enough to close this as a duplicate.

## Related

- astral-sh/uv#8217 (open issue), **Notify users when a new Python patch version is available** — The motivating example is a CPython security patch, but the requested trigger is a newer patch release becoming available, not whether the selected interpreter is affected by a specific advisory.
- astral-sh/uv#23224 (open issue), **Audit installed Python version(s) for vulnerabilities** — Motivated by the same eMudhra incident and proposes auditing the current or installed managed interpreters on demand, not warning automatically during ordinary interpreter selection.
- astral-sh/uv#16616 (closed issue), **Add a hint when a stable version of Python is available** — Requests a hint when a command such as `uv run` uses a prerelease and a stable build is available. This is a selection-time precedent, not a security check.
- astral-sh/uv#16619 (merged pull request), **Warn on managed prerelease interpreters when a stable build is available** — Implements astral-sh/uv#16616 in interpreter discovery. Its trigger is a managed prerelease with a matching stable build; it does not warn on affected stable releases.
- astral-sh/uv#22938 (merged pull request), **Sync latest Python releases, Python 3.11.18, 3.12.16, 3.13.18, 3.14.10, 3.15.2** — Added the fixed CPython versions to uv’s managed download catalog in 0.13.6. It did not add a warning when an older interpreter is selected.
- astral-sh/uv#22777 (merged pull request), **Update rustls-webpki after the eMudhra incident** — Rejects chains containing the compromised keys in uv’s own Rust TLS stack. It does not change Python’s `ssl` behavior or implement an interpreter warning.
- astral-sh/setup-uv#1171 (open issue), **Warn the user when they select an eMudhra-able uv version** — Confirms the cross-repository counterpart: it asks the GitHub Action to warn about the selected uv executable, not the Python interpreter uv selects.

## Supporting Evidence

- The Python release team’s October 26, 2026 announcement identifies CPython 3.11.18, 3.12.16, 3.13.18, 3.14.10, and 3.15.2 as the releases that block the affected keys in `ssl` (CVE-2026-115557; python/cpython#160040). These are upstream release thresholds, not proof that a distributor’s older version lacks a backport.
- `CHANGELOG.md` records the uv-side mitigations separately: 0.13.4 removed the affected bundled root, 0.13.5 included Rust TLS chain rejection and refreshed managed builds with updated pip certificate bundles, and 0.13.6 added the releases with CPython’s own `ssl` block. The 0.13.10 build refresh also updated the catalog, not the warning behavior.
- `crates/uv-python-discovery/src/installation.rs` has a targeted managed-prerelease warning. `docs/concepts/python-versions.md` documents the managed-only upgrade path and notes that exact patch-pinned virtual environments are not transparently upgraded.

## Search Scope

Searched astral-sh/uv’s open and closed issues and open, closed, and merged pull requests via `gh`: literal eMudhra and intermediate CA terms, CPython patch versions, CVE-2026-115557, and the upstream tracker identifier; conceptual interpreter selection warnings, patch and stable-release notifications, Python vulnerability audits, and blocking affected versions; and fix-oriented managed-build refreshes, bundled roots, and Rust TLS certificate rejection. Checked the recent pull request index, release notes, and candidate comment and fix chains. Ruled out astral-sh/uv#22789 (Docker base-image CA bundle), astral-sh/uv#23269 and astral-sh/uv#23302 (removing additional eMudhra certificates from uv’s bundle), and astral-sh/uv#18506 (dependency-audit roadmap, not interpreter diagnostics).
