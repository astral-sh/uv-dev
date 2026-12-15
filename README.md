# `uv lock -P <package>` mixes conflicting groups when `uv.lock` contains Python resolution markers

Issue: astral-sh/uv#23838

Classification: bug

## Summary

In a project that declares `main` and `compat-lowest` conflicting, a fresh lock selects
`platformdirs` 4.15.1 for `main` and 4.3.6 for `compat-lowest`. When the lock contains Python
resolution markers, `uv lock -P platformdirs` can remove 4.15.1 and make both groups use 4.3.6.
This reproduces on the reported uv 0.13.15 and at the reported 0.12.3–0.12.4 regression boundary.

## Classification

This is a targeted-upgrade regression, not a marker-order-only diff. The older version still
satisfies `main`'s lower bound, so the result does not show an unsatisfied requirement. It does
show that upgrading the selected package drops the newer version allowed in `main` and makes
both groups use the version pinned in `compat-lowest`.

The saved-fork scheduling change in astral-sh/uv#21000 exposes the bug by solving the pinned
fork first. The root cause is version preference reuse across disjoint conflict scopes, not a
dependency constraint leaking between forks. The same reuse can affect a fresh lock with
conflicting extras, without relying on saved fork order or Python markers.

## Reproduction

**Outcome: reproducible.** Tested on Ubuntu 24.04.5 LTS (x86_64) with CPython 3.12.3 on
December 15, 2026. The reporter did not specify a Python version. Used the installed uv 0.13.12
and official PyPI release binaries for 0.12.3, 0.12.4, and 0.13.15, with a separate temporary
project and cache for each run and the default public PyPI index for dependencies.

```toml
[project]
name = "test"
version = "0.1.0"
requires-python = ">=3.11"
dependencies = ["platformdirs>=4.3.6", "pydantic>=2.4.2"]

[dependency-groups]
compat-lowest = [
  "platformdirs==4.3.6",
  "pydantic==2.4.2; python_version < '3.13'",
  "pydantic==2.8.0; python_version >= '3.13'",
]

[tool.uv]
package = false
conflicts = [[{ group = "main" }, { group = "compat-lowest" }]]
```

```sh
uv lock --python /usr/bin/python3
cp uv.lock fresh.lock
uv lock --python /usr/bin/python3 -P platformdirs
```

The first lock selected 4.15.1 for `main` and 4.3.6 for `compat-lowest` on all four uv versions.
It saved `compat-lowest` resolution markers on both sides of Python 3.13. Expected: the targeted
upgrade keeps the 4.3.6 pin scoped to `compat-lowest` and retains the newer selection for `main`.

| uv | Result after `-P platformdirs` |
| --- | --- |
| 0.12.3 | Lock unchanged byte-for-byte. |
| 0.12.4, 0.13.12, 0.13.15 | Resolved 11 packages instead of 12 and printed `Updated platformdirs v4.3.6, v4.15.1 -> v4.3.6`. The lock reordered its resolution markers, removed the 4.15.1 package entry, and pointed both dependency lists at the sole 4.3.6 entry without a Python marker. |

Controls on uv 0.13.15:

- A second `uv lock` without `-P` left the original lock unchanged.
- Replacing the two marked `compat-lowest` pins with an unconditional `pydantic==2.8.0` still
  produced Python resolution markers in the fresh lock and the same downgrade with `-P`. Explicit
  Python markers in `pyproject.toml` are therefore not required for the observed downgrade.
- Removing `pydantic` from `compat-lowest` while keeping it in `main` removed the resolution
  markers. In that variant the targeted upgrade left the lock unchanged, with both versions intact.

Existing tests reviewed cover parts of the scenario, not the full sequence:

- `crates/uv/tests/lock/lock.rs:16598`, `lock_upgrade_package`: after relaxing two constraints,
  upgrades `anyio` without upgrading `idna`; there are no conflicting groups or Python forks.
- `crates/uv/tests/lock/lock.rs:32399`, `lock_fork_strategy_with_python_environments`: verifies
  version choices in fresh locks with configured Python environments across scheduling policies.
- `crates/uv/tests/lock_scenarios/lock_conflict.rs:20`, `conflicting_extras_with_python_forks`:
  snapshots Python-specific versions alongside unrelated conflicting extras and checks `--locked`,
  not a targeted upgrade.

The parent test in astral-sh/uv-dev#3457 reproduces the sequence with a local package index and
synthetic versions. Before the fix, it passed while expecting the downgrade. Changing the
expectation to retain both versions failed at the targeted-upgrade snapshot: uv resolved four
packages instead of five and reported the same `platformdirs` downgrade as the PyPI fixture.

## Fix

**Outcome: fixed.** A targeted upgrade drops the requested package's lockfile preferences but
reuses saved resolution forks. In the failing run, the resolver first selected `platformdirs`
4.3.6 under `compat-lowest` on Python 3.13+, then logged `Using preference platformdirs 4.3.6`
while solving `main`, where `compat-lowest` was excluded. The single-preference path only checked
the index, and the multiple-preference path ranked preferences by Python and platform markers
without filtering incompatible conflict scopes.

Candidate selection now filters out preferences whose conflict marker is disjoint from the
active fork's conflict marker. It applies the same filter to single and multiple preferences,
keeping fallback across Python or platform environments within compatible conflict scopes. The
fix does not change scheduling or lockfile serialization.

The parent test now reads the upgraded lock with `uv tree --frozen` and checks `main` on both
sides of Python 3.13 and `compat-lowest` across the Python split. The existing
`requirements_txt_simple_conflict_markers` export test covered a distinct manifestation in a
fresh lock: the `cu124` fork's `idna` bound selected `anyio` 1.3.1, and the resolver reused that
version in the base fork with neither extra active. The corrected export snapshot expects
`anyio` 4.3.0 for the base project while retaining 1.3.1 when the constrained `cpu` extra is
active.

Validation: 15 focused debug-profile tests passed across `lock`, `lock_scenarios`, and `project`,
including the upgraded-lock tree round trip, fresh-lock export round trip, standard package
upgrades, and Python-only fork scheduling. The debug binary also retained both `platformdirs`
versions on the original PyPI fixture, with the frozen tree reporting 4.15.1 for `main` and
4.3.6 for `compat-lowest` on Python 3.13. `cargo fmt --all -- --check` and `git diff --check`
passed.

## Follow-up

The issue discussion proposes keeping the fork order recorded in `uv.lock` stable when reusing
saved forks. That is separate from the version-selection fix: preserving order might avoid this
trigger, but the fresh-lock export case shows that disjoint forks can share an inappropriate
preference even without a saved order. The preference filter does not make fork order stable.

### Lower-bound compatibility testing

The reporter uses `compat-lowest` to keep the normal and lower-bound selections reproducible in
one lockfile. The group's Python-marked pins let them choose the oldest releases with suitable
wheels for each interpreter, avoiding source builds where possible. An exact pin also makes an
incompatible constraint fail resolution in that branch. In contrast, `--resolution lowest-direct`
selects the lowest *compatible* direct dependency version (`docs/concepts/resolution.md:310`):
another requirement, including a development dependency, can raise the effective floor and leave
the declared minimum untested. The resolution strategy is not a substitute for locking both
branches with those explicit pins.

The wheel example has a narrower scope than reported. PyPI metadata confirms that Pydantic 2.8.2
pins `pydantic-core` 2.20.1, but that release lists CPython 3.13 wheels, including manylinux x86_64.
It does not list a compatible CPython 3.14 wheel. This illustrates why the reporter wants
interpreter-specific pins; it is not an additional reproduction of the targeted-upgrade bug.

## Related

- astral-sh/uv-dev#3457 — Parent regression test for the targeted upgrade with conflicting groups and Python forks.
- astral-sh/uv#22040 (open issue) — The same targeted-lock path can reorder existing Python/platform resolution markers without changing versions. Its follow-up examples also show equivalent marker rewrites, not the loss of a version from a conflicting group.
- astral-sh/uv#21000 (merged pull request) — Extends Python-bound `fork-strategy` scheduling to initial states from both configured environments and saved lockfile markers. The 0.12.4 release notes confirm its inclusion. It originally fixed astral-sh/uv#20999, which concerned configured environments ignoring `fork-strategy`.
- astral-sh/uv#23403 (closed, unmerged pull request) — Proposed preserving the saved fork processing order for astral-sh/uv#22040 while retaining sorting for configured environments. Its tests target marker order, not version selection across conflicting groups, so it is not an established fix for this report.

## Supporting Evidence

- `docs/concepts/resolution.md:641` describes separate resolution for declared conflicts.
  `docs/concepts/projects/sync.md:170` documents single-package upgrades.
- `crates/uv-lock-operations/src/lock.rs:963` shows when saved fork markers become the resolver's
  initial environments. `crates/uv-resolver/src/resolver/mod.rs:391` sorts those initial forks by
  the lower Python bound; completed forks can contribute version preferences at
  `crates/uv-resolver/src/resolver/mod.rs:512`.
- `crates/uv-resolve-operations/src/locked_requirements.rs:70` filters lockfile preferences for
  targeted upgrades. `crates/uv-resolver/src/candidate_selector.rs:182` filters and ranks the
  applicable preferences during resolution.
- `changelogs/0.12.x.md:607` lists the scheduling change in uv 0.12.4 (August 13, 2026), after
  uv 0.12.3 (August 7, 2026).

## Search Scope

Searched open and closed issues and open, closed, and merged pull requests with `gh`. Literal searches covered `uv lock -P`, `--upgrade-package`, `resolution-markers`, `platformdirs`, and `compat-lowest`; broader searches covered selective upgrades, downgrades, conflicting groups and extras, saved-fork re-resolution, and fork preferences without package or platform names. Fix-oriented checks covered `fork-strategy`, initial fork ordering, the 0.12.3–0.12.4 release boundary, and linked fixes and follow-ups.

The proposed astral-sh/uv-dev#2121 change for astral-sh/uv#22040 restores marker order in the
serialized lock without changing solver selection. The failure in astral-sh/uv#23142 also starts
from a saved forked lock, but it fails on an impossible macOS architecture fork rather than
completing with the wrong version; astral-sh/uv#23481 addresses that platform issue. The report
in astral-sh/uv#23727 also involves a pin affecting an inactive scope, but concerns eligibility of
yanked files; neither file for `platformdirs` 4.3.6 is yanked on PyPI. The report in
astral-sh/uv#23410 and its fix, astral-sh/uv#23541, concern a dependency edge with an always-false
marker, not a change in the selected version.

Pull request: https://github.com/astral-sh/uv-dev/pull/3458
