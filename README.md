# Track metadata-free lockfile fixes for extras, index pins and workspaces

Issue: astral-sh/uv#23716

Classification: bug

## Summary

With `lock-without-metadata`, `uv lock --check` can reject an unchanged or freshly regenerated lock, or accept a stale lock after source declarations change. The lead example is a dependency locked to the second searchable index: that registry entry doesn't say whether a group pinned the package there or the first index didn't have it. If a removed pin changes which index a fresh resolution would select, accepting the old lock is incorrect. The report also covers conflicting extras, conditional and explicit index pins, and workspace lock reuse under `--no-sources`.

Nine open, stacked PRs address the cases individually. The issue collects their merge order and combined validation; astral-sh/uv#21163 is the merged preview implementation, not a fix for these cases.

## Draft response

With the preview enabled, `uv lock --check` should accept an unchanged lock and reject it when removing a pin would change the selected index. The later-searchable-index case is covered by astral-sh/uv#23712, separately from the explicit-index case in astral-sh/uv#23709. The nine fixes are still open. Let's use this issue to track merge order and combined validation, and keep implementation review on the individual PRs.

## Classification

This is a correctness bug in preview lock freshness validation, not a request for new functionality. The PRs predate the issue and confirm individual cases, but none tracks the full set or the combined validation. The stack tip's own change is limited to dynamic workspace members. The closest earlier extra-validation fix covered a different declaration shape; the evidence does not show that fix regressed.

## Related

The open PRs are listed in dependency order, as confirmed by their base and head branches.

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

## Supporting Evidence

- The checkout's lock validator reconstructs requirements when declarations are missing. Its generic source matcher accepts a registry for an unpinned registry requirement; the selected registry alone cannot establish whether a group pin selected it. The stack changes lock validation and adds 29 named integration tests, including checks for `--no-sources`, `--no-sources-package`, narrowed pins, and workspace reuse.
- The reporter counted 95 failures across 86 projects: 74 rejected unchanged locks, three rejected regenerated locks, and 18 accepted stale locks. They report that all 589 checks that passed in both lock modes on main continued to pass, that 80 additional passing runs covered 69 of the unchanged-lock cases, and that all 18 stale locks were detected. These are reported run results, not independently rerun here; the 35 runs that also exposed ordinary-lock problems are outside this preview-only tally.
- The reporter also repeated historical-project, ecosystem, and forced-preview Rust-suite checks from astral-sh/uv#21163. They report that the stack did not lower the ecosystem lock or offline-check counts. One workspace-move test changed from an expected build error to a stale-lock diagnostic; the remaining Rust-suite failures were attributed to blocked downloads, failures on unmodified preview, or a test requiring preview off.

## Search Scope

Searched open and closed issues and open, closed, and merged PRs in astral-sh/uv. Literal searches covered `lock-without-metadata`, `lock --check`, `mismatched resolved dependencies`, compatible extras, conditional and explicit index pins, competing extra indexes, `--no-sources`, and dynamic workspace bounds. Broader searches covered offline re-resolution, conflict markers, registry precedence and fallbacks, lookahead, and dynamic metadata builds. Checked PR branches, regression diffs, comments, and historical fixes.

The earlier astral-sh/uv#22046 report and merged astral-sh/uv#21951 and astral-sh/uv#22055 address a conflicting group that lists the same requirement with and without an extra, not a group that activates multiple compatible extras or a removed index pin. The fixes in astral-sh/uv#23645 and astral-sh/uv#23637 concern index selection during fresh resolution, not reuse of an existing metadata-free lock. The cases in astral-sh/uv#23073 and astral-sh/uv#23109 concern internal specifier mismatches in locks with saved declarations. The other fresh-lock failures in astral-sh/uv#23561 and astral-sh/uv#23326 stem from conflict ordering and an omitted direct wheel, respectively. The report in astral-sh/uv#23298 concerns changes to an unrequested extra in ordinary locks and points users toward the preview; astral-sh/uv#23385 records the preview requirement without changing freshness validation.
