# Make `zip-codec` the default ZIP backend

**Issue** astral-sh/uv#23959

**Classification** enhancement

## Summary

The reporter asks uv to switch its default ZIP backend from `async-zip` to `zip-codec` after a full preview cycle and names astral-sh/uv#23467 as the prerequisite. The report gives no failing command, error, affected version, or platform.

astral-sh/uv#23467 introduces the opt-in ZIP backend. astral-sh/uv#23670 and astral-sh/uv#23671 extend it to wheel writing, Windows launchers, and wheel metadata, with separate performance follow-ups for installation and metadata reads. The default switch remains a separate follow-up.

## Draft response

Let’s use this issue to track the default switch. The opt-in is still under review in astral-sh/uv#23467, which keeps `async-zip` as the default. Once a release includes the preview, please try `--preview-features zip-codec` in your usual workflows and report any compatibility or performance regressions here. We can revisit the default after a full preview cycle.

## Classification

The issue proposes changing uv’s intended default after a full opt-in preview cycle. The existing pull requests introduce and extend the preview while retaining `async-zip` as the default. This issue is the only tracker found for promoting `zip-codec` to the default.

## Related

- astral-sh/uv#23467 (open pull request) — Add zip-codec as a preview backend for ZIP extraction and zipapp detection. The named prerequisite introduces `--preview-features zip-codec` for extraction and zipapp detection. The backend selector still uses `async-zip` when the preview is disabled.
- astral-sh/uv#23670 (open pull request) — Use the zip-codec preview for wheel builds and Windows launchers. Extends the opt-in to wheel writing and compatible Windows launchers. It retains `async-zip` for launchers targeting Python versions before 3.13 because those versions lack ZIP64 support in `zipimport`.
- astral-sh/uv#23671 (open pull request) — Read wheel metadata and variants with the zip-codec preview. Extends the opt-in to local and remote wheel metadata and variants. The preview series identifies this as the point where the opt-in can be evaluated across its intended operations with the existing HTTP request sequence.
- astral-sh/uv#23474 (open pull request) — Start extracting wheels during download with zip-codec. Addresses an installation performance tradeoff in the preview by overlapping extraction with the wheel download. It covers the full-wheel installation path.
- astral-sh/uv#23475 (open pull request) — Fetch remote zip-codec wheel metadata in fewer HTTP requests. Addresses a separate performance tradeoff in the preview by reducing HTTP requests when resolution only needs wheel metadata.
- astral-sh/uv#21644 (closed issue) — ZIP extraction rejects DEFLATE-compressed empty directory with data descriptor. A maintainer closed this specific archive compatibility report because it was being tracked with `zip-codec`. It concerns rejection of a valid compressed empty directory during streaming extraction.

## Supporting evidence

The preview pull request adds `ZipBackend::current()` in `crates/uv-preview/src/lib.rs`. It selects `ZipCodec` when the ZIP preview is enabled and falls back to `AsyncZip` when there is no preview configuration or the flag is disabled. The authors identify the metadata PR as the completion point for the initial opt-in. All three PRs were open when this issue was triaged. The latest release checked was uv 0.13.16, whose notes contain no ZIP backend rollout. astral-sh/uv#23467, astral-sh/uv#23670, and astral-sh/uv#23671

The series also proposes an `async-zip` benchmark baseline for extraction, metadata reads, and wheel builds. It gives maintainers a comparison point for evaluating the preview. astral-sh/uv#23472

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with the authenticated GitHub CLI. Literal queries covered `zip-codec`, `async-zip` and `async_zip`, `ZIP backend`, `full preview cycle`, and the referenced pull request. Conceptual and fix-oriented queries covered switching or stabilizing a ZIP backend, wheel and archive extraction, the compressed empty-directory error, and the TAR preview rollout. Indexed PR searches missed known matches, so the check also covered titles and states for 1,300 recent PRs and followed the preview series and linked discussions. Ruled out astral-sh/uv#22094 because it switched the TAR backend, astral-sh/uv#23332 because it fixed inconsistent ZIP size validation, and astral-sh/uv#13286 because it requests packaging and running zipped projects.
