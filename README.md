# Cannot declare conflicts between root dependency groups in a workspace root without [project]

Issue: astral-sh/uv#23478

Classification: enhancement

## Summary

On uv 0.13.10 (released November 24, 2026), `uv lock` rejects a `tool.uv.conflicts` set between two `[dependency-groups]` at a workspace root with `members = []` and no `[project]`. In the Windows 11 report, groups `a` and `b` pin different versions of `six`; the first `{ group = "a" }` selector produces ``Expected `package` field in conflicting entry: { group = "a" }``. Giving the root a project name lets locking proceed. The request is to keep the root unnamed and still declare the groups mutually exclusive.

## Draft response

uv reads `tool.uv.conflicts` at a workspace root without `[project]`, but each selector there needs a named package. That lets you refer to named workspace members, not to dependency groups defined on the unnamed root itself. If naming the root is an option, add a `[project]` name and set `package = false` under `[tool.uv]` to prevent uv from building or installing the root during sync. Declaring conflicts between those groups while keeping the root unnamed would require new support.

## Classification

This is an enhancement because the requested capability is missing: the conflict model requires a package identity, and the test suite explicitly expects rejection of group-only selectors in a `pyproject.toml` without `[project]`. That test uses a different dependency and does not need an explicit workspace-members table; neither the `six` pins nor Windows explains the rejection. The uv 0.11.4 fix added support for reading root declarations that identify named packages, not for targeting unnamed root groups. There is no evidence that a working capability regressed or that another issue already tracks this request.

## Related

- astral-sh/uv#21424 (closed) — Reports the same missing-`package` diagnostic from a root conflict declaration, but for a group/extra pair. The maintainer explained that uv 0.11.4 began reading the configuration and recommended naming the owning package. That advice does not address groups owned by a root with no package name.
- astral-sh/uv#18879 (closed) — `uv lock` on uv 0.11.2 ignored `tool.uv.conflicts` at a root without `[project]`, even when both selectors explicitly named workspace members. This report is about a declaration that uv reads but rejects because its selectors target the unnamed root.
- astral-sh/uv#18886 (merged) — Fixed astral-sh/uv#18879 in uv 0.11.4, released April 8, 2026. It reads conflicts from a non-project root and tests explicit member-package selectors; it also tests that omitting `package` there is rejected. It did not add a way to target unnamed root groups.

## Supporting Evidence

- `crates/uv-workspace/src/workspace.rs:886` uses `to_conflicts()` for a non-project root. `crates/uv-pypi-types/src/conflicts.rs:586` rejects a selector that has neither an explicit package nor a default one. The named-project path in `crates/uv-workspace/src/pyproject.rs:187` supplies `project.name` as the default.
- `crates/uv/tests/lock_scenarios/lock_conflict.rs:2340` snapshots the reported error for two conflicting groups in a manifest with no `[project]`. `crates/uv/tests/lock/lock.rs:29241` and `crates/uv/tests/lock/lock.rs:29401` distinguish accepted named-member conflicts from a missing package selector at a non-project root. The assessment is based on the source and existing snapshots; no new reproduction was run.
- `docs/concepts/projects/config.md:158` documents `tool.uv.package = false` for keeping a named project out of the environment.

## Search Scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh`, using the diagnostic, `tool.uv.conflicts`, `uv lock`, `[dependency-groups]`, `members = []`, and wording such as virtual workspace, non-project root, and root dependency groups. Checked the regression claim and the uv 0.11.4 and 0.13.10 release notes. PR keyword search missed even the known merged fix, so recent PR listings, issue timelines, and linked PRs supplemented it. Ruled out astral-sh/uv#17855 because its conflict example concerns named members and its main discussion is about workspace-root semantics, and astral-sh/uv#13540 and astral-sh/uv#20840 because they address selecting root groups from a member, not declaring conflicts between them.
