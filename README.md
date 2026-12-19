# `uv audit` mismatch by package name

**Issue** astral-sh/uv#24129

**Classification** `bug`

## Summary

The reporter uses an internal package whose name is also registered on PyPI. Their example creates a standalone local project named `numpy`, adds it to a different project through a `file://` dependency, and runs `uv audit` with uv 0.14.0 on Arch Linux. They report that the audit displays vulnerabilities for NumPy on PyPI. Advisory results should reflect the identity of the package recorded in the lockfile.

No duplicate or prior fix was found. The closest history covers workspace exclusions, private-package audit policy, and the distinction between registry status checks and OSV vulnerability lookups.

## Draft response

Your local `numpy` example shows a bug in how `uv audit` attributes findings. In 0.14.0, uv sends the locked name and version to OSV as a PyPI package even when the dependency comes from a local path. A match can therefore make an advisory for NumPy on PyPI appear to apply to your unrelated local project. The next step is to cover this case with a regression test that checks advisory attribution for both a local dependency and its PyPI namesake.

## Classification

In 0.14.0, `uv audit` includes versioned local dependencies outside the workspace and queries OSV in the PyPI ecosystem using only the locked name and version. An advisory for a different PyPI project can therefore be reported as a known vulnerability in the local dependency. The same lookup appears in 0.13.12, and no earlier fix or existing discussion tracking this specific mismatch was found.

## Related

- astral-sh/uv#18506 (open) — The comments discuss excluding internal packages from OSV lookups by index or name and preserving coverage for PyPI mirrors. That discussion is about keeping internal names private. This report is about assigning a public advisory to an unrelated local package.
- astral-sh/uv#18322 (merged) — Excluded workspace members because they lack a meaningful external identity for advisory lookup. A separate project added by a local path is outside that exclusion.
- astral-sh/uv#18936 (merged) — Uses the locked source to filter the separate malware check during installation. The explicit `uv audit` vulnerability lookup still uses name and version.
- astral-sh/uv#24083 (merged) — Clarified after 0.14.0 that flat-index packages are excluded from PEP 792 project-status checks and still included in vulnerability lookups. The change was a comment and left OSV matching unchanged.

## Supporting evidence

- The 0.14.0 lockfile traversal includes reachable dependencies with a version when they are outside the workspace. Its package view yields a name and version. [Lockfile audit traversal](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-lock/src/lock/mod.rs#L3752)
- `audit_lock` accepts every dependency that passes that traversal and passes the resulting name/version pairs to the OSV client. It obtains registry indexes separately for PEP 792 project-status checks. [Audit operation](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-audit-operations/src/lib.rs#L57)
- The OSV query supplies the dependency name, version, and the literal ecosystem `PyPI`. The text renderer groups findings by name and version and presents them as known vulnerabilities. [OSV query construction](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-audit/src/service/osv.rs#L329) · [Text output](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-audit-operations/src/lib.rs#L250)
- The same dependency selection and OSV request construction were present in 0.13.12. The flat-index clarification merged on December 18, 2026, after the December 17 release of 0.14.0. [0.13.12 audit operation](https://github.com/astral-sh/uv/blob/0.13.12/crates/uv-audit-operations/src/lib.rs#L57) · [0.13.12 OSV query](https://github.com/astral-sh/uv/blob/0.13.12/crates/uv-audit/src/service/osv.rs#L329) · [0.14.0 release](https://github.com/astral-sh/uv/releases/tag/0.14.0)

## Search scope

Searched open and closed issues and open, closed, and merged pull requests using `uv audit`, `mismatch by package name`, `numpy`, and `0.14.0`, then broader searches for false positives, same-name packages, local paths, and wrong-package findings. Searched separately for OSV matching, package origin, private indexes, and package exclusions. Reviewed the `area:uv-audit` label, roadmap comments, linked items, PR listings, and audit-file history. GitHub’s PR keyword search omitted known PRs, so listings, links, and commit history supplemented it. Ruled out astral-sh/uv#22985 and astral-sh/uv#22990 because they concern duplicate advisory records for the same package, and astral-sh/uv#14030 because it concerns conflicting installed modules. Verification was source-only.
