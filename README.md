# uv fails with numba again (backtracks into ancient unbuildable versions or installs pre-release without need)

**Issue** astral-sh/uv#24235

**Classification** duplicate

## Summary

astral-sh/uv#12060 is the canonical discussion for the NumPy-first fallback to Numba 0.53.1, with another instance in astral-sh/uv#17649. The constraint removes that old release, and uv 0.14.0’s prerelease policy can admit a beta after stable candidates are rejected on the current path.

The reporter used uv 0.14.0 on arm64 macOS. The reproduction targets Python 3.14 via `uv pip compile --no-config --python-version 3.14 -`. The issue form lists Python 3.15 separately.

| Input | Reported selection |
| --- | --- |
| `numpy`, then `sparse` | `numpy==2.6.0` and `numba==0.53.1` |
| `sparse`, then `numpy` | `numpy==2.5.5` and `numba==0.68.1` |
| `numpy`, then `sparse`, with `-c` containing `numba>=0.61` | `numpy==2.6.0` and `numba==0.63.0b1` |

In the NumPy-first case, the reporter saw uv reject Numba 0.68.1, 0.68.0 and 0.67.0 and log that it was deprioritizing and backtracking on NumPy. The supplied commands show compile selections. The historical reports document the downstream build failure for the old Numba and llvmlite pair.

## Draft response

This matches the resolver behavior tracked in astral-sh/uv#12060. In that case, uv also reselected the newest NumPy after reprioritizing and fell back to Numba 0.53.1 through a transitive dependency. Please add your `sparse` reproducer there.

The default prerelease policy can fall back to a beta once stable Numba candidates have been ruled out with the selected NumPy. Try adding `numpy<2.6` to your constraints file to steer the solve toward the working NumPy 2.5.5 and Numba 0.68.1 pair. To exclude Numba prereleases, use `--prerelease-package numba=disallow`.

## Classification

astral-sh/uv#12060 already tracks the same order-sensitive backtracking with direct NumPy and transitive Numba, including reselecting NumPy after conflict reprioritization. The older heuristic improved specific examples, and the targeted follow-up for this transitive case closed unmerged. The beta result is consistent with the documented stable-first fallback on the same NumPy-first path.

The key match is the transitive dependency in astral-sh/uv#12060. The maintainer traced a restart that selected NumPy before reaching Numba through umap-learn. Here, `sparse` takes the place of umap-learn. The maintainer reported that Numba 0.62.0 resolved the original example against the then-current package index and could still reproduce the old failure with a historical cutoff. The resolver follow-up closed unmerged. That history supports using the open discussion for the new package versions.

## Related

- astral-sh/uv#12060 (open) — `uv pip install` resolution fails whereas `pip install` has no issues. Closest match. With NumPy first and Numba reached through umap-learn, uv keeps the newest NumPy and selects Numba 0.53.1, whose llvmlite fails to build. Reversing the inputs helps. A maintainer traced how conflict reprioritization can still reselect NumPy when Numba is transitive, and redirected the matching scikit-gstat report in astral-sh/uv#17338 here.
- astral-sh/uv#17649 (open) — Resolver pins direct dependency instead of backtracking, causing Python-incompatible resolution. The openai-whisper case likewise holds the newest direct NumPy, backtracks transitive Numba to 0.53.1 and fails to build llvmlite despite a working older-NumPy solution. Maintainers linked this to astral-sh/uv#12060 and distinguished version selection from retrying failed builds.
- astral-sh/uv#6209 (closed) — `uv pip compile` selects old version; different behavior between install vs. compile. Earlier report for the same command and input-order symptom. NumPy first selected Numba 0.51.2 and an llvmlite too old for the target Python. Numba was direct there, and the issue was closed by documentation of ordering in astral-sh/uv#6211.
- astral-sh/uv#8157 (closed) — Tracking issue: uv backtracks on the wrong package. Historical tracker explicitly lists recent NumPy leading to ancient Numba and an llvmlite that fails to build. It was closed by the conflict reprioritization heuristic in astral-sh/uv#9843.
- astral-sh/uv#9843 (merged) — Change backtracking when packages conflict too much. Introduced culprit and affected-package tracking and improved an older NumPy and Numba example. The culprit diagnostic comes from this heuristic, which can undo decisions without permanently excluding the selected NumPy version.
- astral-sh/uv#15969 (closed) — Prioritize unspecified over conflict late to improve numba resolution. Follow-up aimed specifically at the transitive Numba case in astral-sh/uv#12060. It closed unmerged, leaving the proposed heuristic change unreleased.
- astral-sh/uv#19993 (merged) — Support transitive pre-release dependencies. Shipped in uv 0.12.0 and expanded prerelease fallback to transitive dependencies. The stable-first change in astral-sh/uv#20302 tries stable candidates under the active constraints before considering a beta, which explains how uv 0.14.0 can admit one without an explicit prerelease request.

## Supporting evidence

The uv 0.14.0 code emits the culprit diagnostic before calling `backtrack_package`. It records a change in package priority and an attempt to undo decisions. The earlier maintainer trace shows how the resolver can then pick NumPy first again. The `sparse` results come from the report, and the detailed resolver trace comes from the earlier case. [uv 0.14.0 resolver source](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-resolver/src/resolver/mod.rs#L3346-L3366)

In `if-necessary` mode, uv tries stable candidates under the active constraints before considering prereleases. The lower bound `numba>=0.61` excludes the old stable selection without constraining NumPy. If NumPy 2.6.0 stays selected and all remaining stable Numba candidates are rejected, the default can consider the reported beta. The stable result with NumPy 2.5.5 shows that another resolution path exists. [uv 0.14.0 prerelease compatibility](https://github.com/astral-sh/uv/blob/0.14.0/docs/pip/compatibility.md#pre-release-compatibility)

## Search scope

Searched open and closed issues with authenticated gh for NumPy, Numba, sparse, the reported versions and the exact culprit diagnostic. Ran separate searches for compile input order, old sdists and Python compatibility, wrong-package backtracking and conflict reprioritization, and prerelease fallback with constraints. Searched open, closed and merged PRs by symptom and resolver terminology, checked recent PR listings, and followed maintainer comments and issue timelines to historical fixes. Some PR search requests were rate-limited. Checked the uv 0.14.0 docs and source. Ruled out astral-sh/uv#11981, where sequential uv add calls create a lower bound, and astral-sh/uv#23728 and astral-sh/uv#23744, which concern prerelease selection across conditional workspace or universal-resolution branches.
