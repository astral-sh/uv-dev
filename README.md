# Request: Cache option to keep all wheels

Issue: astral-sh/uv#23509

Classification: enhancement

## Summary

The reporter wants to shrink a persisted CI cache by removing unpacked source distribution trees while keeping both downloaded and locally built wheels. With `setup-uv` pruning disabled, the reporter says the unpacked OpenCV source and build tree takes more than 1 GB on Windows ARM64. Their PowerShell workaround removes `src` directories next to `metadata.msgpack` in versioned `sdists-v*` buckets. OpenCV is an example of the general problem, not a requirement for the requested option.

The closest uv precedent added unpacked-source cleanup to `uv cache prune --ci`, which still drops downloaded wheels. The `setup-uv` default change avoids that eviction by skipping pruning, not by introducing a source-only mode.

## Draft response

`uv cache prune --ci` already removes unpacked source trees and keeps locally built wheels, but it also removes downloaded wheels. Plain `uv cache prune` doesn't strip source trees from active build-cache entries. There isn't a supported option that does both things you're after. For now, leave `prune-cache: false` if keeping both kinds of wheels matters, and avoid relying on uv's internal cache paths. The next step is to agree on a source-only pruning option in uv before considering exposing it in `setup-uv`.

## Classification

This is an enhancement: the request is to make source-tree pruning available independently of downloaded-wheel eviction. The current CLI and action behavior match their existing policies; the report does not show a regression. astral-sh/uv#7394 was resolved by adding source-tree cleanup to `--ci`, and astral-sh/setup-uv#745 was resolved by disabling action pruning by default. Neither provides or separately tracks the requested combination.

The GitHub transfer event on December 2, 2026 and the redirect from astral-sh/setup-uv#1109 confirm that the older reference is the same issue, not a separate duplicate. An action collaborator also noted in the transferred discussion that cache-internal cleanup belongs in uv, not in the action.

## Related

- astral-sh/uv#7394 — **Can cache prune remove unpacked source trees?** (closed issue). Reports large source and build trees left after a successful wheel build. The maintainer chose to clean them in `--ci`; the thread did not track retaining downloaded wheels while doing so.
- astral-sh/uv#7446 — **Prune unzipped source distributions in `uv cache prune --ci`** (merged pull request). Closed astral-sh/uv#7394 by adding source-tree cleanup to the existing `--ci` mode, not by separating it from downloaded-wheel eviction.
- astral-sh/uv#10403 — **Caching behavior with --ci for large libraries** (open issue). Shares the cost of evicting downloaded wheels, but asks to exempt large downloads or add a size threshold; a follow-up asks about pruning stale versions, not about removing only unpacked sources.
- astral-sh/setup-uv#745 — **Default prune-cache: true causes unnecessary PyPI downloads for pre-built wheels** (closed issue). Discussed keeping downloaded wheels while pruning, but was closed after the default changed to skip pruning; it does not track the remaining source-only cleanup work.
- astral-sh/setup-uv#967 — **Change `prune-cache` default to `false`** (merged pull request). Made the policy change motivating this report. Its benchmarks also found that plain `uv cache prune` left fresh wheel and source/build artifacts intact; the action change did not add selective pruning.

## Supporting evidence

At the checked-out revision, `crates/uv-cli/src/lib.rs:734` exposes `--ci` as the CI policy toggle; `--force` only bypasses the cache in-use check. `crates/uv-cache/src/lib.rs:738` puts both downloaded-wheel eviction and cleanup of built source revisions under that same toggle, keeping built wheel archives and resolved metadata. The user-facing policy is documented in `docs/concepts/cache.md:184`. Removing unpacked sources may require fetching them again when a different build is needed, as discussed in astral-sh/uv#7394.

## Search scope

Used authenticated GitHub CLI searches and listings across open and closed uv issues and open, closed, and merged pull requests. Searched the literal wheel-retention request, `cache prune --ci`, `prune-cache`, `sdist`, `sdists-v`, `metadata.msgpack`, and OpenCV/ARM64, then dropped the package and platform to look for unpacked source trees, build artifacts, dangling revisions, and CI cache policy under `area:cache`. Followed issue comments, timeline references, and cache-file history to historical fixes and verified the `setup-uv` transfer and default change. Ruled out astral-sh/uv#7096 (unreferenced source revisions), astral-sh/uv#22171 (temporary build directories in a separate cache bucket), and astral-sh/uv#23290 (pruning packages by environment usage). No separate tracker for source-only pruning while keeping both kinds of wheels surfaced.
