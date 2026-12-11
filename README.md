# Track metadata-free lockfile fixes for extras, index pins and workspaces

Issue: astral-sh/uv#23716

Classification: bug

## Summary

With `lock-without-metadata`, uv 0.13.12 accepts a stale lock after a dependency-group pin to a later
searchable index is removed. It also rejects a fresh, unchanged lock when a dependency group
requests two compatible extras that both conflict with a third. Both behaviors were reproduced
independently with local indexes; ordinary locks behaved as expected in the same fixtures.

This issue tracks the merge order and combined validation of nine follow-up PRs, which also cover
conditional and explicit index pins and workspace lock reuse. astral-sh/uv#21163 is the merged
preview implementation, not a fix for these follow-ups.

## Classification

This is a correctness bug in preview lock freshness validation: one check reuses a lock whose source
no longer matches a clean resolution, and another attempts to re-resolve an unchanged lock. The
ordinary-lock controls distinguish the two reproduced cases from ordinary lock behavior. This
issue tracks the set of follow-ups, not a regression attributed to a specific release upgrade.

## Reproduction

**Outcome: reproducible.** Tested the installed uv 0.13.12 (`x86_64-unknown-linux-gnu`), on Linux
x86_64 with CPython 3.12.3. Used separate temporary projects and caches, with synthetic pure-Python
wheels served by a loopback HTTP server. No public packages, installed build backend, or GitHub
changes were needed. The preview locks were confirmed to omit `package.metadata`.

### Removed pin to a later searchable index

Point `first` and `second` at local simple indexes on the same loopback server. Serve only
`triage-demo==1.0` from `first` and only `triage-demo==2.0` from `second`. Use this manifest
(`PORT` is the server's port):

```toml
[project]
name = "triage-project"
version = "0.1.0"
requires-python = ">=3.12"

[dependency-groups]
dev = ["triage-demo"]

[[tool.uv.index]]
name = "first"
url = "http://127.0.0.1:PORT/first/simple/"

[[tool.uv.index]]
name = "second"
url = "http://127.0.0.1:PORT/second/simple/"
default = true

[tool.uv.sources]
triage-demo = [{ index = "second", group = "dev" }]
```

1. Run `uv lock --preview-features lock-without-metadata`. The lock selects version 2.0 from
   `second`. Run `uv lock --preview-features lock-without-metadata --check --offline --no-cache -v`;
   the unchanged lock passes.
2. Remove only `[tool.uv.sources]` and its entry, leaving the lock and both indexes in place.
   Repeat the check. It unexpectedly exits 0, logs `Existing uv.lock satisfies workspace
   requirements`, and leaves the lock unchanged.
3. Remove `uv.lock` and run the initial lock command again, still without the source pin. The clean
   resolution selects version 1.0 from `first`, and an offline, no-cache check of that new lock
   passes. The original lock should not have been accepted as current.
4. Generate an ordinary lock with the pin, then run the same check without the preview flag. It
   passes before pin removal. After pin removal it exits 1: the verbose log reports that the `dev`
   dependency group changed, and the ensuing resolution fails offline with an empty cache.

### Unchanged lock with two compatible extras

In a separate project with the same `[project]` fields, serve both `triage-demo` versions from a
single loopback default index. Use these declarations instead of the source pin and index pair:

```toml
[project.optional-dependencies]
first = ["triage-demo==1.0"]
second = ["triage-demo==1.0"]
third = ["triage-demo==2.0"]

[dependency-groups]
dev = ["triage-project[first,second]"]

[tool.uv]
conflicts = [
    [{ extra = "first" }, { extra = "third" }],
    [{ extra = "second" }, { extra = "third" }],
]

[[tool.uv.index]]
name = "local"
url = "http://127.0.0.1:PORT/simple/"
default = true
```

1. Run `uv lock --preview-features lock-without-metadata`. It succeeds and resolves three packages.
2. With no changes, run
   `uv lock --preview-features lock-without-metadata --check --offline --no-cache -v`. It exits 1:
   the verbose log reports that resolved dependencies differ for `triage-project[first]` and
   `triage-project[second]`. It attempts a new resolution, which fails with no cached registry
   packages. The check should reuse the unchanged lock without trying to resolve again.
3. Remove the preview lock and repeat both commands without the preview flag. The ordinary lock
   succeeds and the unchanged check exits 0, reusing the lock offline.

These runs cover the reported cases tracked by astral-sh/uv#23712 and astral-sh/uv#23686. They do not
verify the fixes on the stack or reproduce the other index and workspace cases.

## Related

The follow-up PRs are listed in the dependency order recorded by the report. Statuses are from the
prior triage, not verified by the reproduction.

- astral-sh/uv#23686 (open) — Checks two extras requested together by a group when they are compatible with each other but both conflict with a third extra; the old marker comparison can reject a valid lock.
- astral-sh/uv#23635 (open) — Corrects fresh-lock rejection caused by a conflict marker on an index pin from a group that does not participate in the conflict, while retaining checks when sources differ.
- astral-sh/uv#23683 (open) — Checks conditional pins across dependency sections so an unpinned requirement is not matched to a registry available only to a conflicting extra, while accounting for inherited pins.
- astral-sh/uv#23709 (open) — Rejects a stale lock that keeps using an `explicit = true` index after its last applicable pin is removed or disabled. Unlike a later searchable index, this registry is not eligible as an unpinned fallback.
- astral-sh/uv#23710 (open) — Checks both the stale lock and the regenerated lock when an extra's pin becomes platform-specific, including fallback and pin inheritance across extras.
- astral-sh/uv#23711 (open) — Retains declarations for competing indexes on extras when checking the extras individually would select a different index than resolving them together.
- astral-sh/uv#23712 (open) — Direct match for the report's lead example: validates removed, disabled, or narrowed group pins to later searchable indexes and retains declarations where a genuine fallback would otherwise be indistinguishable.
- astral-sh/uv#23713 (open) — Reuses unchanged workspace locks with `--no-sources` when an unpinned requirement still resolves to the local member, with safeguards for moved members and registry precedence.
- astral-sh/uv#23714 (open) — Retains declarations in eligible workspaces so an unchanged version bound on a dynamic member can be checked without an offline metadata build, while changes to the bound still trigger resolution.
- astral-sh/uv#21163 (merged September 15, 2026) — Reimplemented locks that omit `package.metadata` and established offline, empty-cache freshness checking as a validation target. It explains the intended behavior but does not track this follow-up stack.

## Broader Validation (Reported)

- The reporter counted 95 failures across 86 projects: 74 rejected unchanged locks, three rejected regenerated locks, and 18 accepted stale locks. They report that all 589 checks that passed in both lock modes on main continued to pass, that 80 additional passing runs covered 69 of the unchanged-lock cases, and that all 18 stale locks were detected. These are reported run results, not independently rerun here; the 35 runs that also exposed ordinary-lock problems are outside this preview-only tally.
- The reporter also repeated historical-project, ecosystem, and forced-preview Rust-suite checks from astral-sh/uv#21163. They report that the stack did not lower the ecosystem lock or offline-check counts. One workspace-move test changed from an expected build error to a stale-lock diagnostic; the remaining Rust-suite failures were attributed to blocked downloads, failures on unmodified preview, or a test requiring preview off.

## Earlier Reports and Fixes

The earlier astral-sh/uv#22046 report and merged astral-sh/uv#21951 and astral-sh/uv#22055 address a conflicting group that lists the same requirement with and without an extra, not a group that activates multiple compatible extras or a removed index pin. The fixes in astral-sh/uv#23645 and astral-sh/uv#23637 concern index selection during fresh resolution, not reuse of an existing metadata-free lock. The cases in astral-sh/uv#23073 and astral-sh/uv#23109 concern internal specifier mismatches in locks with saved declarations. The other fresh-lock failures in astral-sh/uv#23561 and astral-sh/uv#23326 stem from conflict ordering and an omitted direct wheel, respectively. The report in astral-sh/uv#23298 concerns changes to an unrequested extra in ordinary locks and points users toward the preview; astral-sh/uv#23385 records the preview requirement without changing freshness validation.
