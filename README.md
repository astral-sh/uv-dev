# `uv lock -P <package>` mixes conflicting groups when `uv.lock` contains Python resolution markers

Issue: astral-sh/uv#23838

Classification: bug

## Summary

The reporter runs `uv lock` and then `uv lock -P platformdirs` on a project with Python >=3.11 and explicitly conflicting `main` and `compat-lowest` groups. `main` allows `platformdirs>=4.3.6`; `compat-lowest` pins it to `4.3.6` and has separate `pydantic` pins below and at or above Python 3.13. The fresh lock contains `platformdirs` 4.15.1 for `main` and 4.3.6 for `compat-lowest`. After the targeted upgrade, the supplied diff shows 4.15.1 removed and both groups pointing to 4.3.6, in addition to the change in marker order.

The reporter saw this with uv 0.13.15 on Ubuntu 24.04 amd64 and reports that it first appears in uv 0.12.4, with 0.12.3 working as expected. The closest existing issue tracks marker-order churn, not a change in the selected versions.

## Draft response

`uv lock -P platformdirs` should leave the 4.3.6 pin scoped to `compat-lowest`. Your diff shows that `main` loses its newer version, so this is more than the marker reordering in astral-sh/uv#22040. The next step is to turn your two-command example into a regression test that checks the version selected for each group on both sides of Python 3.13. For now, keep the known-good lockfile rather than accepting the downgrade.

## Classification

This is a correctness bug in targeted re-resolution: the documented behavior is to resolve declared conflicts separately and to upgrade the selected package within the applicable constraints. The older version satisfies `main`'s lower bound, but that does not account for the loss of the newer candidate when `main`'s own constraints still permit it. The lockfile diff shows a selection change, not just a different serialization of the same resolution.

The release boundary is consistent with astral-sh/uv#21000, which changed how the resolver schedules saved forks. That confirms a relevant scheduling change, not that it caused a cross-group preference or constraint to be reused in this case. The historical fix addressed `fork-strategy` being ignored for configured environments; it did not fix this downgrade before it returned. No existing item was found that tracks the same version-selection failure.

## Related

- astral-sh/uv#22040 (open issue) — The same targeted-lock path can reorder existing Python/platform resolution markers without changing versions. Its follow-up examples also show equivalent marker rewrites, not the loss of a version from a conflicting group.
- astral-sh/uv#21000 (merged pull request) — Extends Python-bound `fork-strategy` scheduling to initial states from both configured environments and saved lockfile markers. The 0.12.4 release notes confirm its inclusion. It originally fixed astral-sh/uv#20999, which concerned configured environments ignoring `fork-strategy`.
- astral-sh/uv#23403 (closed, unmerged pull request) — Proposed preserving the saved fork processing order for astral-sh/uv#22040 while retaining sorting for configured environments. Its tests target marker order, not version selection across conflicting groups, so it is not an established fix for this report.

## Supporting Evidence

- `docs/concepts/resolution.md:615` describes separate resolution for declared conflicts. `docs/concepts/projects/sync.md:158` documents single-package upgrades and the role of dependency constraints.
- `crates/uv-lock-operations/src/lock.rs:962` shows when saved fork markers become the resolver's initial environments. `crates/uv-resolver/src/resolver/mod.rs:391` sorts those initial forks by the lower Python bound; completed forks can contribute version preferences at `crates/uv-resolver/src/resolver/mod.rs:512`. These are relevant places to trace, not a confirmation of how the reported version was selected.
- GitHub release notes list the scheduling change in uv 0.12.4 (August 13, 2026), not uv 0.12.3 (August 7, 2026). The before-and-after resolver behavior is reported, not independently reproduced.

## Search Scope

Searched open and closed issues and open, closed, and merged pull requests with `gh`. Literal searches covered `uv lock -P`, `--upgrade-package`, `resolution-markers`, `platformdirs`, and `compat-lowest`; broader searches covered selective upgrades, downgrades, conflicting groups and extras, saved-fork re-resolution, and fork preferences without package or platform names. Fix-oriented checks covered `fork-strategy`, initial fork ordering, the 0.12.3–0.12.4 release boundary, and linked fixes and follow-ups.

The proposed astral-sh/uv-dev#2121 change for astral-sh/uv#22040 restores marker order in the serialized lock without changing solver selection. Astral-sh/uv#23142 looked similar because it also starts from a saved forked lock, but it fails on an impossible macOS architecture fork rather than completing with the wrong version; astral-sh/uv#23481 addresses that platform issue. Astral-sh/uv#23727 also reports a pin affecting an inactive scope, but it concerns eligibility of yanked files; neither file for `platformdirs` 4.3.6 is yanked on PyPI. Astral-sh/uv#23410 and its fix, astral-sh/uv#23541, concern a dependency edge with an always-false marker, not a change in the selected version.
