# Enforce registry archive sizes

Issue: astral-sh/uv#23666

Classification: duplicate

## Summary

The reporter asks uv to reject wheels and source distributions whose measured byte counts differ from the registry's advertised sizes. The check should apply to ordinary indexes, flat indexes, and distributions loaded from `uv.lock`, both before an archive enters the cache and before a cached archive is reused. Archives without advertised sizes should still work.

astral-sh/uv-dev#1816 is the exact match. astral-sh/uv-dev#1815 is its warning stage, astral-sh/uv#21717 is lockfile-only groundwork, and astral-sh/uv#21609 is the narrower merged `pylock.toml` cache check.

## Draft response

Please follow astral-sh/uv-dev#1816 for this change. uv currently treats registry sizes as advisory. The open PR covers rejecting mismatched wheel and source archives before caching them and checking their measured sizes before reuse, across ordinary indexes, flat indexes, and `uv.lock`. Archives without a declared size would still be supported. Enforcement builds on the warning phase proposed in astral-sh/uv-dev#1815.

## Classification

The open astral-sh/uv-dev#1816 was created on September 15, 2026, before astral-sh/uv#23666 was opened on December 9, 2026. Its scope matches the entire request, including cache publication, cache reuse, and absent sizes. The earlier merged cache fix applies to authoritative `pylock.toml` sizes, not registry-advertised sizes, so it does not establish a regression here.

## Open design question: cache reuse

The assigned maintainer, EliteTK, suggested checking registry sizes only when populating the cache and trusting entries on reuse. This would narrow the original request and astral-sh/uv-dev#1816; no decision was recorded in the issue discussion.

The existing authoritative-size check compares the expected size with the byte count recorded in cache metadata; it does not reread the archive. A population-only check would not detect a conflict when the expected size changes after an entry was cached. astral-sh/uv-dev#1816 exercises this case by populating the cache with the correct size, then using a conflicting `uv.lock` size in an offline run. The design choice is whether that run should reject the cached entry or trust it.

## Related

- astral-sh/uv-dev#1816 (open) — Enforce registry archive sizes. Makes advertised sizes authoritative for ordinary indexes, flat indexes, and `uv.lock`; rejects mismatching wheels and source distributions before cache publication, requires a matching measured size for cache reuse, and supports missing sizes.
- astral-sh/uv-dev#1815 (open) — Warn on incorrect registry archive sizes. The enforcement PR is stacked on this warning phase, which compares the same byte counts before cache publication and during cache reuse but warns rather than rejecting registry mismatches.
- astral-sh/uv#21717 (open) — Enforce archive sizes recorded in `uv.lock`. Would enforce sizes during preparation and cache reuse for locked distributions but leaves ordinary index metadata advisory. Review explains the resulting inconsistency: the cache records measured bytes, whereas `uv.lock` stores the advertised size.
- astral-sh/uv#21609 (merged) — Validate archive sizes before reusing cached distributions. Closes the cache-reuse gap for authoritative `pylock.toml` sizes, including registry and direct-URL distributions and wheels built from source. It does not make registry-advertised or `uv.lock` sizes authoritative.

## Supporting evidence

- In the checkout, `crates/uv-resolver/src/version_map.rs`, `crates/uv-resolver/src/flat_index.rs`, and `crates/uv-lock/src/lock/mod.rs` construct registry wheels and source distributions with `size_is_authoritative: false`. The lock reader retains the recorded size without enabling enforcement.
- `crates/uv-distribution/src/distribution_database.rs` and `crates/uv-distribution/src/source/mod.rs` require an authoritative registry size for their mismatch checks. `crates/uv-distribution/src/index/registry_wheel_index.rs` applies the same requirement when screening cache entries. The `pylock.toml` path in `crates/uv-lock/src/lock/export/pylock_toml.rs` marks registry sizes authoritative instead; the cache-reuse fix is listed in the uv 0.12.16 changelog.
- The enforcement diff makes sizes authoritative in index, flat-index, and lockfile distribution construction. Its tests change warning expectations to hard failures for wheels and source archives, including offline runs with previously cached artifacts and conflicting lockfile sizes.

## Search scope

Searched astral-sh/uv open and closed issues and open, closed, and merged pull requests using authenticated GitHub CLI queries and pull-list metadata when the search endpoint did not reliably return pull requests. Literal queries covered the title, archive size mismatch, advertised or missing sizes, flat indexes, `uv.lock`, and cached archives. Conceptual queries covered wheel and source distribution byte counts, Simple API and `--find-links` metadata, locked installs, and cache reuse. Separate cause and fix checks covered `pylock.toml`, HTTP `Content-Length` and truncated transfers, ZIP validation, and merged size checks. Inspected the proposed PR stack and its prerequisite. Ruled out astral-sh/uv-dev#2176, which uses advertised sizes to optimize wheel metadata range requests; astral-sh/uv#23332, which compares ZIP entry sizes inside a wheel; and astral-sh/uv#17943, which concerns an invalid HTTP HEAD response, not registry archive metadata.
