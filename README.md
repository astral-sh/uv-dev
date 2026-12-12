# Yanked exact pin under inactive marker/extra/group leaks onto active non-pinned resolution

Issue: astral-sh/uv#23727

Classification: bug

## Summary

On a fresh `uv sync`, a Windows-only exact pin to yanked `pkg-c==2.0.0` affects a Darwin-only `pkg-c>=1.0.0` requirement: uv installs 2.0.0 for Darwin even though non-yanked 1.0.0 satisfies the active requirement. The reporter observed this on Darwin 27.2.0 arm64 with CPython 3.12.15 and uv 0.13.5 and 0.13.14. The platform-marker behavior reproduces from a fresh lock on Linux with a Darwin target and with an equivalent native Linux fixture.

The report supplies a concrete manifest only for the platform-marker case. Separate fixtures reproduce the leak across declared conflicts between extras, dependency groups, and workspace projects, and when reusing platform-scoped pins from an existing lockfile or `uv pip compile --universal` output.

## Classification

This is a candidate-selection correctness bug for disjoint resolver forks. It is reasonable for the universal lockfile to record the yanked release for the Windows pin; the unexpected result is installing it for the Darwin range despite an eligible non-yanked release. The narrower `uv pip compile` fix in astral-sh/uv#23394 shipped in 0.13.10 on November 24, 2026, and covers an unsatisfiable output-pin marker, not a pin with a satisfiable marker restricted to another fork. The project behavior reproduces before and after that fix; there is no known-good version in this report.

## Reproduction

**Outcome: reproducible.** Tested on Linux x86_64 with CPython 3.12.3, using the installed uv 0.13.12 and official Linux release binaries for uv 0.13.5 and 0.13.14. No native macOS run was performed.

In a temporary directory, serve a local HTTP Simple API at `/simple/pkg-c/` linking to `pkg_c-1.0.0-py3-none-any.whl` and `pkg_c-2.0.0-py3-none-any.whl`, with SHA-256 link fragments and `data-yanked="broken"` only on the 2.0.0 link. Both wheels are pure Python. With no `uv.lock` or `.venv`, use this `pyproject.toml` (substitute the server port):

```toml
[project]
name = "app"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = [
    "pkg-c>=1.0.0; sys_platform == 'darwin'",
    "pkg-c==2.0.0; sys_platform == 'win32'",
]

[tool.uv]
index-url = "http://127.0.0.1:8000/simple/"
```

```sh
uv sync --no-cache --no-install-project --no-python-downloads \
  --python /usr/bin/python3.12 --python-platform aarch64-apple-darwin
.venv/bin/python -c 'from importlib.metadata import version; print(version("pkg-c"))'
```

All three uv versions warned that `pkg-c==2.0.0` was yanked, locked only that version of `pkg-c` behind `darwin or win32`, and printed `2.0.0` from the new environment. These fresh-lock controls gave the same results on all three versions:

| Variant | Installed `pkg-c` |
| --- | --- |
| Delete the Windows pin; still target Darwin | 1.0.0, no yank warning |
| Keep the pin; target `x86_64-pc-windows-msvc` | 2.0.0, as explicitly requested |
| Change the range marker from `darwin` to `linux`; omit `--python-platform` | 2.0.0, reproducing on the native host |
| Keep both requirements; add `environments = ["sys_platform == 'darwin'"]` under `[tool.uv]` | 2.0.0, even though the lock records Darwin as its only supported platform |

The integration fixtures use package `a` (non-yanked 0.1.0, yanked 1.0.0). The baseline also picked yanked 1.0.0 for the range with declared extra, group, and workspace-project conflicts. Without `conflicts`, the group fixture forces a single version in a jointly installable lock; an unselected group can legitimately constrain that version. The reporter's extra, group, and workspace configurations were not provided, so the confirmed results apply to the tested disjoint configurations.

The baseline also leaked a Windows-only preference to a new Darwin fork when re-locking after exact pins were removed from the project. In `uv pip compile --universal`, the same leak occurred with a Windows-only yanked preference in `requirements.txt` from an earlier compile. Neither path requires a current input pin to the yanked release.

## Fix

**Outcome: fixed.** The shared `AllowedYanks` policy previously reduced exact requirements and saved preferences to package/version pairs. Once a pin authorized a yank, the version map cached its files as eligible for all resolver forks. The fix retains markers and the owning project, extra, or group for requirements, and retains the saved marker for lockfile and compile-output preferences. Candidate selection uses the current fork to determine whether yanked files are eligible. The lazy version map caches the two eligibility states separately, for wheels and source distributions.

Both parent regressions in `crates/uv/tests/sync/sync.rs` passed on the original checkout while expecting the bad resolution. With corrected snapshots and before the production change, the platform case still installed 1.0.0 and the extra case still resolved only one version of `a`. Both updated tests now install 0.1.0 for the unpinned scope and 1.0.0 for the pinned scope. The tests also read the generated lockfile with `--frozen` to check the pinned branch.

Focused debug-profile validation passed:

- `cargo test --locked -p uv --test sync sync_yanked_pin_in_`: platform markers and conflicting extras, groups, and workspace projects, including frozen syncs.
- `cargo test --locked -p uv --test pip_compile yanked`: exact and indirect yank behavior, plus reuse of an existing Windows output pin on Windows but not Darwin.
- `cargo test --locked -p uv --test lock lock_yanked_preference_in_disjoint_fork`: produce a Linux/Windows lock, remove the input pins, then re-lock for Darwin and confirm Windows still uses its saved pin.
- The existing `lock_preference`, `lock_project_with_scoped_override_yank`, `shadowed_scoped_override_candidate_policy`, and `multiple_group_conflicts` tests also pass. A local debug run with `tool.uv.environments` restricted to Darwin selected 0.1.0 without a yank warning; jointly installable groups still shared the pinned 1.0.0.

## Related

- astral-sh/uv-dev#3439 — Parent regression tests for the platform and conflicting-extra cases.
- astral-sh/uv#23394 (merged PR) — Filters existing output-file preferences whose markers can never match in `uv pip compile --universal`, preventing such a preference from allowing a yank. The report instead concerns a fresh project lock and an input pin that is valid in one platform branch but not another.
- astral-sh/uv#23728 (open issue) — Companion report about a pin in an unrelated member, extra, or group affecting the version installed for an active member. It concerns prerelease admission and stable-first fallback, not the registry yank exception, and reports correct behavior for its standalone platform split.
- astral-sh/uv#19970 (merged PR) — Documents that explicitly scoped dependency overrides grant yank permission across the resolution even when their override scope is not selected. This is relevant to the shared candidate-policy design, but the reported manifest uses ordinary dependencies, not scoped overrides.
- astral-sh/uv#23637 (merged PR) — Prevents an explicit index from a dependency group from affecting a base dependency when its marker cannot match the project’s supported Python range. An analogous policy-scope problem, but the fix applies to index routing, not yanked version eligibility.

Prior triage found no duplicate. It also distinguished astral-sh/uv#21430, astral-sh/uv#21435, and astral-sh/uv#23551 (recording yanked files for an already selected version), astral-sh/uv#19112 (installing from an existing lock after a yank), and astral-sh/uv#11104 (omitting groups from locking entirely).

Pull request: https://github.com/astral-sh/uv-dev/pull/3440
