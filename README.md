# Remove tokio-tar backend

Issue: astral-sh/uv#23458

Classification: duplicate

## Summary

The issue was filed to track removal of uv's legacy `astral-tokio-tar` backend. The open astral-sh/uv#23375 already implements that removal, astral-sh/uv#22094 established `tar-codec` as the default, and astral-sh/uv#22955 documents a case that still relies on the legacy fallback. The tracker reports no new failure, command-specific symptom, or affected version.

## Draft response

This tracks astral-sh/uv#23375, which is still open. uv has defaulted to `tar-codec` since 0.13.0; that PR removes the legacy backend and its `UV_LEGACY_TAR_BACKEND` opt-out. If you rely on the fallback for a specific archive, please share that case on astral-sh/uv#23375. The PR is linked to close this tracker when it merges.

## Classification

The open PR astral-sh/uv#23375 was opened on November 23, 2026, before this tracking issue was filed on November 30, 2026. The PR and issue cover the same removal, and the PR already links this issue for closure. This is a duplicate for triage purposes because discussion can stay on the existing PR, not because a PR was opened in response to the issue. The issue does not report incorrect behavior or a regression.

## Related

- astral-sh/uv#23375 — **Remove tokio-tar backend** (open PR). This is the exact implementation: the diff removes the `astral-tokio-tar` dependency and `UV_LEGACY_TAR_BACKEND`, leaving `tar-codec` as the sole backend. It explicitly links astral-sh/uv#23458 for closure.
- astral-sh/uv#22094 — **Use tar-codec by default** (merged PR). This made `tar-codec` the default in uv 0.13.0 for tar extraction, `uv_build` sdist creation, and `uv publish` metadata reading. It deliberately kept the legacy opt-out; it did not remove the backend.
- astral-sh/uv#22955 — **0.13.0: sdists in pre-POSIX (v7) tar format fail with "invalid tar identity"** (closed issue). A maintainer explicitly points to astral-sh/uv#23375 as the end of the legacy workaround for these nonconforming sdists. It documents a compatibility consequence, not a separate request to remove the backend.

## Supporting evidence

`crates/uv-static/src/lib.rs` defaults to `TarBackend::TarCodec` but still selects `TarBackend::TokioTar` when `UV_LEGACY_TAR_BACKEND` is true in the checked-out revision. `CHANGELOG.md` documents the default switch and opt-out under 0.13.0. The open removal PR deletes both the legacy dependency and the flag; its review also discusses sharing the decoder policy between extraction and publishing so the removal does not discard the workaround for full-width tar owner or group names.

## Search scope

Authenticated `gh` searches covered open and closed issues and open, closed-unmerged, and merged PRs. Literal terms included `tokio-tar`, `astral-tokio-tar`, `UV_LEGACY_TAR_BACKEND`, and `tar backend`; conceptual and fix-oriented checks covered `tar-codec`, tar extraction, legacy archive fallback, the default-backend migration, and linked sdist compatibility fixes. PR text search did not return the known removal PR, so the 1,350 most recent repository PRs across base branches were also filtered by title and body. The strongest matches were checked against their comments, cross-references, diffs, and the 0.13.0 release notes.

The closed astral-sh/uv#22425 was particularly close in wording but only proposed documenting the fallback, not removing it. The closed astral-sh/uv#3423 and merged astral-sh/uv#7271 addressed the older PowerPC failure by switching to a fork, not retiring the backend. The linked astral-sh/uv#22510 and astral-sh/uv#22522 fixed full-width tar header handling during extraction; that compatibility fix is distinct from removing the legacy backend.
