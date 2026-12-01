# Cached PEP 658 metadata is reused when the index advertises a different core-metadata hash

Issue: astral-sh/uv#23488

Classification: bug

## Summary

The reporter uses `uv pip compile` with uv 0.13.10 and a private-style JSON Simple index. The index serves a fresh project listing that changes the `core-metadata` hash for an unchanged wheel filename and URL. With the existing cache, compilation reportedly keeps a dependency from the old `.whl.metadata` sidecar and does not request the replacement. A fresh `--cache-dir` produces the expected dependency set. The reporter also raises the possibility of reuse across users when an index serves different metadata at the same location and those users share a cache; the supplied reproduction demonstrates a change over time, not that multi-user deployment.

The checkout confirms the cache-hit path. The issue was closed as not planned, and the proposed fix in astral-sh/uv#23489 was closed without merging. The earlier download-time verification change in astral-sh/uv#21563 deliberately left cache hits unchecked.

## Maintainer Position

Maintainer `konstin` clarified that uv does not support changing the contents and advertised hash for the same wheel filename and URL. An index must keep a hash-advertised file immutable; if the bytes served at installation differ from the expected hash, the install fails verification. The fresh-cache result in the report is a diagnostic comparison, not an indication that uv supports replacing wheel files in place.

The reporter accepted the immutability requirement and withdrew the report and proposed fix. That outcome does not change the source finding: a warm metadata cache can skip the sidecar download and its hash check during resolution. The discussion did not separately address the reported shared-cache scenario.

## Classification

The original triage classified the cache behavior as a correctness bug: a current Simple response identifies different metadata, yet a reusable sidecar entry can cause resolution to use the old dependencies. That classification describes the cache behavior and does not imply that in-place replacement is supported. It is not a regression of the download-time verification introduced in 0.12.13; astral-sh/uv#21563 explicitly left cached sidecars out of its scope. astral-sh/uv#23489 was created in response to the report, so it does not make the report a duplicate.

## Related

- astral-sh/uv#23489 — **Closed without merging: Key cached PEP 658 metadata by the advertised metadata hashes.** It proposed keying the sidecar metadata cache by the artifact URL and advertised hashes, with a `uv lock` test that expects a second sidecar fetch when the advertised hash changes at an unchanged URL.
- astral-sh/uv#21563 — **Merged PR: Verify sidecar hashes.** Released in uv 0.12.13, it added verification for freshly downloaded PEP 658 sidecars and explicitly left cached sidecars unchecked. It explains why download-time verification does not catch this case.

## Source Evidence

- `crates/uv-client/src/registry_client.rs:1203`: `wheel_metadata_registry` builds the sidecar cache entry from the effective index, package, and wheel filename-derived key, without the advertised metadata hashes. It calls `verify_metadata_hashes` inside the response callback at `crates/uv-client/src/registry_client.rs:1229`.
- `crates/uv-client/src/cached_client.rs:299`: a fresh, decodable entry returns the cached payload without running the response callback. The Simple response and the sidecar have separate cache lookups, so a fresh index listing does not by itself invalidate the sidecar entry.
- `crates/uv/tests/lock/lock.rs:13291`: the existing hash test exercises sidecar downloads with both fresh and cached index responses, not reuse of cached sidecar metadata after a change in the advertised hash. The diagnosis is based on source inspection and the report; the reproduction and proposed test were not run as part of this handoff.

## Search Scope

Searched open and closed issues and open, closed, and merged PRs via GitHub CLI, including PR listings when keyword search missed known PRs. Literal searches covered PEP 658, `core-metadata`, `.whl.metadata`, and `no-store`. Symptom searches covered a missing sidecar request and different compile results with a fresh cache. Separate cause and fix searches covered sidecar verification, metadata cache keys, in-place wheel replacement, and shared private-index caches, using `area:cache` and `area:registry` as additional filters. Inspected candidate discussions, linked fixes, and release notes.

Ruled out astral-sh/uv#18049: the maintainer identified an invalid wheel filename, and correcting it restored the request. Also ruled out astral-sh/uv#5351 and its fix astral-sh/uv#5654: they concern a cached Simple listing hiding new versions, not reuse of a sidecar after a fresh listing advertises a different hash. astral-sh/uv#23132 concerns query strings altered in cached dependency URLs, not changed sidecar hashes.
