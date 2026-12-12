# Prerelease pin in unrelated workspace member (inactive marker) leaks prerelease onto active member

Issue: astral-sh/uv#23728

Classification: duplicate of astral-sh/uv#6127

## Summary

On macOS, a clean `uv sync --no-cache --no-install-workspace` installs `pkg-c==2.0.0a1` for a member that only requires `pkg-c>=1.0.0`. The prerelease pin is Windows-only and comes from a sibling member that the root does not depend on. Moving the pin into an unselected extra or excluded dependency group has the same effect. Putting both requirements in the same project dependency list lets uv split the resolution and install stable `1.0.0` on macOS. The report gives uv 0.13.5 and 0.13.14.

The open resolver issue astral-sh/uv#6127 covers the missing split between dependency branches. The older per-fork prerelease fix in astral-sh/uv#5150 applies when the resolver has already made the split; the same-project control still works.

## Draft response

I reproduced this on uv 0.13.14 targeting macOS. The fresh lockfile contains only `2.0.0a1`, so sync is installing the version the workspace resolver selected. This is another case of astral-sh/uv#6127: requirements from separate branches are resolved together where they need separate platform forks. Let's track the workspace, extra, and group cases there.

As a workaround, set `environments = ["sys_platform == 'win32'", "sys_platform != 'win32'"]` under `[tool.uv]` and run `uv sync` again. In the reproduction, that locks the prerelease for Windows and installs `1.0.0` on macOS without dropping Windows support.

## Classification

The open discussion at astral-sh/uv#6127 includes a reproduction where platform-disjoint requirements from differently named parents are resolved together and produce a false conflict. In this report the broad requirement can accept the Windows prerelease, so the missing split silently selects the wrong version rather than failing. Tightening the macOS-side requirement to `==1.0.0` in the same workspace produces the false conflict, and explicitly splitting Windows and non-Windows fixes both variants. That makes the new report a distinct symptom of the same open resolver problem. The scope of the older prerelease fix is not regressing: its same-list scenario still separates stable and prerelease, and the workspace behavior was also reproduced on uv 0.11.26 and 0.12.0.

## Related

- astral-sh/uv#6127 (open issue) — Canonical discussion. The original report concerns a transitive edge disjoint from its parent; a December 10, 2026 follow-up reproduces a false conflict across two separately marked parent branches. A maintainer recommends separate Windows and non-Windows environments, which also fixes the new reproduction.
- astral-sh/uv#4579 (closed issue) — Tracks keeping prerelease settings separate across existing forks. It does not track the failure to create a split across workspace members, extras, or groups.
- astral-sh/uv#5150 (merged PR) — Closes astral-sh/uv#4579 and adds universal compile tests with platform-marked requirements in the same dependency list. Those tests cover prerelease selection across existing forks, not a missing split across separate branches.
- astral-sh/uv#6143 (closed, unmerged PR) — An aggressive-forking experiment that resolved the original astral-sh/uv#6127 reproduction but was never shipped. It documents prior work on when to split, rather than changing the prerelease selection policy.

## Supporting Evidence

- Used local, platform-independent wheels at `1.0.0` and `2.0.0a1`, a fresh lockfile and virtual environment for each case, and `uv sync --python-platform aarch64-apple-darwin --no-index --find-links <wheel-dir> --no-cache --no-install-workspace`. This checks macOS marker behavior from Linux; it is not a native macOS run.
- On 0.13.14, 0.13.5, 0.12.0, and 0.11.26, the workspace, unselected extra, and excluded group fixtures all lock only `2.0.0a1` with no platform-resolution split. The single-list control with disjoint markers locks both versions and installs `1.0.0` for the macOS target. On 0.13.14, even adding an explicit Darwin marker to the stable requirement does not help if the requirements remain in separate members.
- On 0.13.14, changing that Darwin-marked member to pin `1.0.0` exactly produces “No solution found when resolving dependencies”: uv treats the two members as incompatible. Explicit Windows/non-Windows environments resolve the exact-pin case and also restore the stable macOS install for all three reported placements while keeping the Windows prerelease in the lock.
- `docs/concepts/projects/workspaces.md` describes the shared workspace lock; `docs/concepts/projects/sync.md` explains that `--no-install-workspace` only skips installing members themselves. `docs/concepts/resolution.md` describes stable-first prerelease selection, and `crates/uv-resolver/src/prerelease.rs` maps `if-necessary-or-explicit` to the same stable-first policy as `if-necessary`. The observed difference is in the lock, not install-time marker handling or a changed default.

## Search Scope

Searched open and closed issues and checked open, closed, and merged PRs using literal terms (`if-necessary-or-explicit`, `2.0.0a1`, `pkg-c`, `--no-install-workspace`) and separate queries for workspace members, extras, and groups. Broadened to stable preference, disjoint and transitive markers, and universal resolver forking; followed issue timelines and fixing PRs and checked release and resolver history. Ruled out astral-sh/uv#19593 (an explicit global `--prerelease=allow` affects different packages), astral-sh/uv#18123 (an existing lock retains a prerelease), astral-sh/uv#6176 (applying markers after a fork has been created), and astral-sh/uv#13070 (source/index selection for an inactive extra, not version selection).
