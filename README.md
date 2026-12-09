# Universal lock: a `sys_platform == "android"` fork cannot be satisfied by android-only wheels (fails on 0.12.14+, resolves on 0.12.13)

Issue: astral-sh/uv#23632

Classification: duplicate

## Summary

The report describes fresh `uv lock --python 3.14` failing in an Android split of a Python-version-only `tool.uv.environments` entry. The resolver rejects `sherpa-onnx-core==1.13.8` even though PyPI has Android wheels for that release. The release has no sdist; it has wheels for other platforms as well. The reporter also observes that uv 0.12.17 accepts the lock written by 0.12.13 and that forcing a new solve with `--upgrade` exposes the failure in the downstream project without editing its manifest.

The split is already documented in astral-sh/uv#22805, and the fix in astral-sh/uv#22806 covers it as well as the explicitly Android-only environment. The fix first shipped in uv 0.13.5; fresh resolution also succeeds in uv 0.13.13.

## Draft response

This is the same Android split reported in astral-sh/uv#22805, not just the Android-only `environments` case. The fix in astral-sh/uv#22806 first shipped in uv 0.13.5. I verified that the split fails on 0.12.14 through 0.12.17 and resolves on 0.13.5 and 0.13.13, using static `psutil` metadata to avoid building it. `uv lock --check` can pass on the older lock because it checks whether that lock is up to date, not whether a fresh solve would succeed.

Please retry with uv 0.13.13 using `uv lock --upgrade --dry-run --python 3.14`. That forces a new solve without rewriting your lockfile. If it still fails on your project, please share the new split and error output.

## Classification

Duplicate of astral-sh/uv#22805. Its second reproduction uses the same `sherpa-onnx-core` release, Python-only `environments`, complementary Android dependency markers, and wheel-coverage error; only the dependency creating the split differs. The 0.12.13-to-0.12.14 regression predates the released fix, and there is no evidence that the fixed behavior has regressed. The successful lock check is consistent with the documented freshness check, not a second resolver bug. The broader environment includes Android, so the fork is not impossible merely because Android was not named explicitly; the fix recognizes the wheels rather than skipping the fork.

## Related

- astral-sh/uv#22805 (closed issue) — Canonical report. Its second reproduction uses complementary `certifi` markers to create the same split and records the same 0.12.13/0.12.14 boundary and error for the same `sherpa-onnx-core` version.
- astral-sh/uv#22806 (merged pull request) — Closes the original issue. Adds Android OS and architecture markers to the resolver's wheel-tag inference. Its integration test targets an explicitly Android environment, but the PR verifies both original examples, including the induced split. Released in uv 0.13.5 on October 22, 2026.
- astral-sh/uv#21672 (merged pull request) — Changed required-environment wheel coverage to be evaluated within each fork, first shipped in uv 0.12.14 on September 15, 2026. This explains when the missing Android mapping surfaced in the split; it did not add that mapping.
- astral-sh/uv#14977 (merged pull request) — Added Android handling to lockfile wheel filtering. It did not add the resolver-side wheel-to-marker inference needed during a fresh solve.

## Verification

Used official Linux x86-64 binaries, CPython 3.14.10, and the public PyPI index in a scratch directory. The new report's fixture was tested with static metadata for `psutil==7.2.2` (no dependencies without extras) so no `psutil` build was needed. With no existing lockfile, `uv lock --python 3.14` resolved three packages on 0.12.13; fresh dry runs on 0.12.14, 0.12.15, 0.12.16, and 0.12.17 failed with the reported Android split and `sherpa-onnx-core` diagnostic. On 0.12.17, `uv lock --check --python 3.14` accepted the 0.12.13 lock. Fresh dry runs on 0.13.5 and 0.13.13 both resolved three packages. The original report's `certifi` fixture also failed on 0.12.14 and succeeded on 0.13.5 and 0.13.13 with builds disabled. These checks cover resolution, not installation on Android or the full downstream project.

## Search Scope

Searched open and closed issues and pull requests, including merged fixes. Literal searches used the Android marker, wheel tag, package name, split and unknown-platform diagnostics, `uv lock --check`, and the version boundary. Conceptual searches separated fresh universal resolution and existing-lock validation from possible causes: wheel-to-marker inference, per-fork required-environment coverage, and impossible-fork pruning. Followed issue timelines, PR discussions and diffs, and release notes. No open tracker for a recurrence after the fix was found.

The apparent overlap with astral-sh/uv#14574 is native Termux binaries, not cross-platform resolution. astral-sh/uv#23142 and its fix astral-sh/uv#23481 concern a different fresh-solve failure: an impossible macOS architecture combination, rather than a valid Android fork with unrecognized wheels. astral-sh/uv#17109 concerns FreeBSD wheels from a split index, and astral-sh/uv#23271 concerns how `environments` and `required-environments` interact generally; neither tracks this Android failure.
