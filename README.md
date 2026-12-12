# Yanked exact pin under inactive marker/extra/group leaks onto active non-pinned resolution

Issue: astral-sh/uv#23727

Classification: bug

## Summary

On a fresh macOS `uv sync --no-cache --no-install-project`, the reporter's local Simple API index offers unyanked `pkg-c` 1.0.0 and yanked 2.0.0. The project declares `pkg-c>=1.0.0` for Darwin and `pkg-c==2.0.0` for Windows. The reporter sees 2.0.0 installed on macOS, where only the range applies, and expects 1.0.0. They report this on uv 0.13.5 and 0.13.14 with Python 3.12.15. They also report variants involving an unselected extra, an excluded dependency group, and an unrelated workspace member, but supply a concrete manifest only for the platform-marker case.

The checkout confirms that yank permission is shared across resolver forks. The closest prior fix, astral-sh/uv#23394, covered an impossible marker on a pin from an existing `uv pip compile --universal` output file, not a fresh project lock. No duplicate or prior fix for the reported case was found.

## Draft response

Thanks for the self-contained example. It’s fine for the universal lockfile to record 2.0.0 for Windows, where you explicitly pin it. That pin shouldn’t make the yanked release eligible on macOS, where the range can use the unyanked 1.0.0. The resolver currently records yank permission by package and version, without keeping the pin’s platform marker. The next step is a fresh-lock regression test that verifies the version selected on each platform. If you can share minimal manifests for the extra, group, or workspace cases, those would help distinguish the same bug from dependencies that must share a version in the universal lock.

## Classification

This is a candidate-selection correctness bug: an exact pin that can apply on Windows should not authorize a yanked version for a disjoint Darwin requirement when an unyanked version satisfies it. Universal locking is expected to consider both branches; including the yanked release for Windows is not itself a bug. The narrower compile fix in astral-sh/uv#23394 shipped in 0.13.10 on November 24, 2026. It did not cover ordinary project requirements or pins that are satisfiable in another branch. The reports on 0.13.5 and 0.13.14 do not establish a regression of that fix.

## Supporting evidence

- `crates/uv-lock-operations/src/lock.rs:973` constructs a universal resolver environment for a fresh lock. `crates/uv-lock-operations/src/lock.rs:992` shows the shared input collection for workspace members, extras, and groups.
- `crates/uv-resolver/src/manifest.rs:187` evaluates input requirements against the optional marker environment. A universal resolution provides no concrete platform at this stage (`crates/uv-resolver/src/resolver/environment.rs:171`), so the Windows-only requirement can contribute to the policy even during a macOS sync.
- `crates/uv-resolver/src/resolver/mod.rs:210` initializes the provider with one `AllowedYanks` policy. `crates/uv-resolver/src/yanks.rs:27` stores exact registry pins by package and version, without the originating marker or scope; `crates/uv-resolver/src/version_map.rs:892` checks that key when evaluating wheels. This confirms cross-fork eligibility from the source; the reporter’s script was not run.
- The extra, group, and workspace variants need separate manifests. Not selecting an extra, group, or member for installation does not by itself make its constraints mutually exclusive at lock time. A jointly installable context may legitimately require the same exact version; test an explicitly disjoint context separately from that case.
- For follow-up, start from a fresh lock and assert both platform outcomes: 1.0.0 for the unpinned branch and 2.0.0 for the pinned branch. Keep the existing impossible-output-pin test in `crates/uv/tests/pip_compile/pip_compile.rs:4048` distinct.

## Related

- astral-sh/uv#23394 (merged PR) — Filters existing output-file preferences whose markers can never match in `uv pip compile --universal`, preventing such a preference from allowing a yank. The report instead concerns a fresh project lock and an input pin that is valid in one platform branch but not another.
- astral-sh/uv#23728 (open issue) — Companion report about a pin in an unrelated member, extra, or group affecting the version installed for an active member. It concerns prerelease admission and stable-first fallback, not the registry yank exception, and reports correct behavior for its standalone platform split.
- astral-sh/uv#19970 (merged PR) — Documents that explicitly scoped dependency overrides grant yank permission across the resolution even when their override scope is not selected. This is relevant to the shared candidate-policy design, but the reported manifest uses ordinary dependencies, not scoped overrides.
- astral-sh/uv#23637 (merged PR) — Prevents an explicit index from a dependency group from affecting a base dependency when its marker cannot match the project’s supported Python range. An analogous policy-scope problem, but the fix applies to index routing, not yanked version eligibility.

## Search scope

Used authenticated `gh` to search open and closed issues and inspect open, closed, and merged PRs. Literal searches covered `pkg-c==2.0.0`, `data-yanked`, `PEP 592`, the `uv sync` invocation, exact pins, and marker, extra, dependency-group, and workspace cases. Broader searches dropped the package and version and looked for universal resolution, disjoint forks, inactive pins, yank allowlisting, existing lock preferences, scoped overrides, and prerelease admission. Followed source history, PR discussions, linked issues, and release notes to distinguish candidate-selection fixes from lockfile output fixes. The plausible astral-sh/uv#21430, astral-sh/uv#21435, and astral-sh/uv#23551 concern recording yanked files for an already chosen version, not opting an entirely yanked version into a fresh solve. Also ruled out astral-sh/uv#19112, which concerns installing from an existing lock after a yank, and astral-sh/uv#11104, which asks to omit groups from locking entirely.
