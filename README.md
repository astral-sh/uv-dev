# `uv audit` mismatch by package name

**Issue** astral-sh/uv#24129

## Summary

The reporter uses an internal package whose name is also registered on PyPI. Their example adds a freshly initialized project named `numpy` as a `file://` dependency of a second project. They report that `uv audit` lists vulnerabilities for NumPy on PyPI. They used uv 0.14.0 and Python 3.15.3 on Arch Linux (x86_64, kernel `7.3.9-arch1-1`).

## Classification

**Bug.** The audit attributes public PyPI advisories to an unrelated local project. The lockfile identifies the source as a local directory. The vulnerability query identifies the package by its PyPI name and version. The behavior was observed in both uv 0.14.0 and 0.13.12. The report presents 0.14.0 as an example and gives no last known-good version.

## Reproduction

**Reproducible.** The official uv 0.14.0 Linux binary and CPython 3.15.3 reproduced the report on Ubuntu 24.04.5 LTS (x86_64, kernel `7.0.0-1020-azure`). With uv 0.14.0 on `PATH`, create two standalone projects in a fresh temporary directory:

```bash
scratch=$(mktemp -d)
cd "$scratch"
export UV_CACHE_DIR="$scratch/cache" UV_PYTHON_INSTALL_DIR="$scratch/python"
export UV_NO_CONFIG=1

uv python install 3.15.3 --no-bin
interpreter=$(uv python find --managed-python 3.15.3)
uv init --vcs none --python "$interpreter" numpy
uv init --vcs none --python "$interpreter" consumer
uv --directory consumer add "numpy @ file://$PWD/numpy"
uv --directory consumer audit
```

The consumer declares `numpy` as a regular dependency and maps it to the local directory in `[tool.uv.sources]`. Its lockfile records `numpy` 0.1.0 with `source = { directory = "…/numpy" }`. The generated local module only prints a greeting. The fixture uses separate project roots and has no explicit workspace or dependency groups.

Against the default OSV service, the audit exited 1 and printed `numpy 0.1.0 has 7 known vulnerabilities:` with no adverse project statuses. One of the findings, `PYSEC-2017-1`, identifies the affected package as `pkg:pypi/numpy` in the public OSV record. Both uv 0.14.0 and the installed uv 0.13.12 also returned seven findings and exit 1 with CPython 3.12.3 when `add --no-sync` was used. [OSV record for PYSEC-2017-1](https://api.osv.dev/v1/vulns/PYSEC-2017-1)

A contributor also reported that the local `numpy @ file://...` dependency was sent to OSV and returned seven PyPI NumPy findings on `main` at commit `26bb5c7`.

A separate run of uv 0.14.0 on the 3.15.3 fixture pointed `--service-url` at a local OSV stub. The stub recorded a single `POST /v1/querybatch` with `{"queries":[{"package":{"name":"numpy","ecosystem":"PyPI"},"version":"0.1.0"}]}`. The request carried no directory source. The stub returned an empty result for that query, and the audit exited 0.

In `crates/uv/tests/build/audit.rs`, `audit_vulnerability_found` locks registry-backed `iniconfig==2.0.0` and checks that a mocked OSV finding appears in the audit output. `audit_reuses_settings_workspace_discovery` creates a workspace and checks discovery and a clean audit of zero packages. The parent regression in astral-sh/uv-dev#3734 covers the standalone local dependency with a mocked advisory for its PyPI namesake.

## Fix

The draft patch in astral-sh/uv-dev#3735 uses the lockfile's local-source predicate to exclude direct local paths before converting packages to OSV name/version queries. This covers local directories, editable directories, and local archives. The traversal follows the dependencies of filtered packages, so their registry-backed dependencies can be audited.

The parent test, `audit_local_directory_matches_pypi` in `crates/uv/tests/build/audit.rs`, passed with its original false-positive snapshot. After changing it to expect exit 0 and zero audited packages, it failed against the original implementation because OSV returned the mocked NumPy advisory. The existing `tool_audit_vulnerability` test in `crates/uv/tests/tool/tool_audit.rs` now also installs the fixture wheel by path and audits the resulting tool lockfile. This second snapshot failed before the fix with the same attribution error. The original flat-index install in that test still exercises advisory reporting.

Seven focused debug-profile integration tests passed after the fix. They cover the local project and tool lockfile round trips, registry and script vulnerability reports, workspace discovery, and PEP 792 project status queries. A separate `uv audit --frozen` round trip through an editable `numpy` dependency confirmed that OSV received only the transitive registry dependency `iniconfig==2.0.0`. The original two-project reproduction against the default OSV service also exited 0 with the patched debug binary and CPython 3.15.3. Formatting and diff checks passed.

### Advisory coverage

A maintainer noted in astral-sh/uv#24129 that Python's package name and version do not establish whether a local path contains the same project published on PyPI. The current lookup can surface relevant advisories for a local copy of a PyPI release. Excluding all direct local paths avoids the reproduced false positive and could also suppress a relevant advisory for such a copy. The recorded validation covers the unrelated namesake and transitive registry dependencies. Advisory coverage for local copies of public releases remains unverified, and the discussion leaves the desired behavior open.

A contributor proposed restricting OSV lookups to registry-backed packages by default and offering an explicit opt-in to name/version matching for local paths, direct URLs, and Git dependencies. This would extend the default exclusion beyond the local paths covered by the draft. The proposal is open, and the contributor is waiting for agreement on the advisory coverage trade-off before opening a PR.

The maintainer pointed to using distinct internal package names as a way to avoid collisions where renaming is feasible. The reporter pointed out that an unrelated project can later register the same name on PyPI. The internal dependency can then trigger the same false positive if a public advisory matches its name and version.

## Related

- astral-sh/uv-dev#3734 added the parent regression for the local NumPy namesake.
- astral-sh/uv#18506 (open) discusses excluding internal names from OSV lookups by index or name while retaining coverage for PyPI mirrors. It addresses disclosure of internal package names.
- astral-sh/uv#18322 (merged) excluded workspace members from vulnerability lookups because they lack a meaningful external identity. The standalone path dependency in this report falls outside that exclusion.
- astral-sh/uv#18936 (merged) uses the locked source to filter the separate malware check during installation. The separate `uv audit` vulnerability lookup continued to query local packages by name and version in 0.14.0.
- astral-sh/uv#24083 (merged) clarified after 0.14.0 that flat-index packages are excluded from PEP 792 project-status checks and still included in vulnerability lookups. The comment change left OSV matching unchanged.

## Supporting evidence

- In 0.14.0, the lockfile traversal included reachable, versioned dependencies outside the workspace. `audit_lock` took the name and version for OSV and separately obtained registry indexes for PEP 792 status checks. [Lockfile traversal](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-lock/src/lock/mod.rs#L3752) · [Audit operation](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-audit-operations/src/lib.rs#L57)
- The OSV client supplies the name, version, and literal ecosystem `PyPI`. The same lookup is present in the 0.13.12 source. The 0.14.0 release was published December 17, 2026, before the December 18 flat-index comment change. [0.14.0 OSV query](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-audit/src/service/osv.rs#L329) · [0.13.12 OSV query](https://github.com/astral-sh/uv/blob/0.13.12/crates/uv-audit/src/service/osv.rs#L329) · [0.14.0 release](https://github.com/astral-sh/uv/releases/tag/0.14.0)
- At `26bb5c7`, `audit_lock` still passes an unrestricted source filter to the traversal and builds the OSV batch from the resulting name/version pairs. The separate project-status lookup uses registry-backed projects and excludes flat indexes. [Audit operation](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-audit-operations/src/lib.rs#L57) · [Lockfile package views](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-lock/src/lock/mod.rs#L6298)

## Search scope

The issue search covered open and closed issues and pull requests for audit false positives, same-name packages, local paths, OSV matching, package origin, private indexes, and exclusions. It also reviewed the `area:uv-audit` label, roadmap comments, linked items, and audit-file history. PR listings and commit history supplemented keyword search. No duplicate or prior fix for the specific mismatch was found. astral-sh/uv#22985 and astral-sh/uv#22990 concern duplicate advisory records for the same package. astral-sh/uv#14030 concerns conflicting installed modules.
