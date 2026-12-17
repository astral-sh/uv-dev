# `uv lock --no-cache` retains stale hash for rebuilt local path / direct-URL `.whl`, producing an un-syncable `uv.lock`

**Issue** astral-sh/uv#24024

**Classification** bug

## Summary

On uv 0.13.17 with Python 3.12 on macOS arm64, the reporter replaced a local wheel at the same path with another wheel of the same filename and version. The replacement changed `Requires-Dist` and the SHA-256 digest. `uv lock --no-cache` resolved the new transitive dependency and wrote its metadata while retaining the old `wheels[].hash`. The next `uv sync --no-cache` failed with `Hash mismatch`. The reporter also saw the mismatch with `uv sync --locked --no-cache`.

The reporter describes the same behavior for wheels at a direct URL. For code-only changes, they report that `uv lock --check --no-cache` and ordinary `uv lock --no-cache` succeed before sync rejects the changed bytes. The attached script demonstrates the local-path case with changed dependency metadata. It was reviewed as text. The other cases and the reported success of `--refresh` are reporter observations. The existing test covers an explicit package upgrade as a way to update a local wheel's digest.

## Draft response

uv keeps the original wheel digest during an ordinary relock, as covered by astral-sh/uv#22083. The bug here is that relocking can use the replacement wheel’s dependency metadata while keeping the original digest. A code-only rebuild can also pass `uv lock --check` because uv normally verifies the wheel bytes during installation. If you intended to replace the wheel, run `uv sync --upgrade-package loc-pkg --no-cache` to update its locked hash and install it.

## Classification

Ordinary relocking intentionally preserves the locked wheel digest, and sync correctly rejects replacement bytes. The correctness bug is that relocking can read changed dependency metadata and write a dependency graph for the replacement wheel while retaining the original wheel's digest. The historical test establishes the hash-preservation policy. No prior fix or active tracker for the mixed metadata and digest was found. The report and source inspection support the classification. The reporter's script was reviewed as text and covers the local-path metadata change.

## Related

- astral-sh/uv#22083 (merged) — Don't skip hash checking for requirements that are not being updated. Shipped in uv 0.12.22 and added a test that replaces a local wheel in place, relocks with --no-cache after a project change, preserves the original digest, and expects frozen sync to reject the replacement. An explicit package upgrade updates the digest. The wheel's dependency metadata stays unchanged in that test.
- astral-sh/uv#475 (closed) — pip-sync doesn't checked if a remote url distribution has changed. This also involved a replacement at an unchanged direct URL. The maintainer closed it after checking cache revalidation with --refresh and --no-cache. It concerned detecting changes to an installed or cached artifact, while this report concerns a digest retained in uv.lock even with a temporary cache.
- astral-sh/uv#23946 (merged) — Honor archive hashes in file URLs during resolution. Shipped in the reported uv 0.13.17 release. It honors an explicit hash fragment on a file URL during resolution. The reported local-path reproducer supplies no hash fragment and uses a digest inherited from uv.lock.

## Supporting evidence

- `Lock::hash_strategy` maps existing locked hashes to a wheel's URL or absolute local path. The project lock operation carries those hashes into ordinary resolution and releases the selected hashes on an explicit unlocked upgrade. `--no-cache` still uses a temporary cache directory. https://github.com/astral-sh/uv/blob/f4541d1/crates/uv-lock/src/lock/mod.rs#L3150-L3207 https://github.com/astral-sh/uv/blob/f4541d1/crates/uv-lock-operations/src/lock.rs#L731-L765 https://github.com/astral-sh/uv/blob/f4541d1/docs/concepts/cache.md#L204-L216
- `Lock::package_metadata` adds a specific locked-hash check for source archives. Built wheels fall back to the resolver hash strategy, which still has the locked digest. A known digest can suppress a full-wheel download or read for hashing, allowing metadata lookup to succeed before the bytes are verified at install time. This accounts for both the old digest surviving resolution and the code-only case passing a lock check. https://github.com/astral-sh/uv/blob/f4541d1/crates/uv-lock/src/lock/mod.rs#L6148-L6195 https://github.com/astral-sh/uv/blob/f4541d1/crates/uv-distribution-types/src/hash.rs#L140-L156 https://github.com/astral-sh/uv/blob/0.13.17/crates/uv-distribution/src/distribution_database.rs#L691
- Resolver output prefers the existing digest for a direct archive URL or local path and attaches dependency metadata from the selected distribution. This can combine the first wheel's digest with the replacement wheel's dependencies. The installation mismatch then protects the digest recorded in the lockfile. https://github.com/astral-sh/uv/blob/0.13.17/crates/uv-resolver/src/resolution/output.rs#L296 https://github.com/astral-sh/uv/blob/0.13.17/crates/uv-resolver/src/resolution/output.rs#L359
- The release test `lock_wheel_path_relock_hash_mismatch` checks that a targeted `uv sync --upgrade-package` accepts the replacement and records its digest. The lock operation treats refresh as a reason to re-resolve and uses the upgrade setting to decide which hashes to release. https://github.com/astral-sh/uv/blob/0.13.17/crates/uv/tests/lock/lock.rs#L2583 https://github.com/astral-sh/uv/blob/f4541d1/crates/uv-lock-operations/src/validated_lock.rs#L274-L292 https://github.com/astral-sh/uv/blob/f4541d1/crates/uv-lock-operations/src/lock.rs#L748-L765

## Search scope

Searched open and closed issues and open, closed, and merged PRs in astral-sh/uv through authenticated gh. Literal searches included “Hash mismatch,” “stale hash,” “lock --check,” “--no-cache,” “Requires-Dist,” and “locked_hashes.” Conceptual searches covered same-version wheel replacement, local paths and direct URLs, lock validation, cache revalidation, and refreshing pinned hashes. For fixes, checked PR titles and bodies, candidate threads and linked fixes, the 0.12.22 and 0.13.17 changelogs, and the reported release's source and test. GitHub rate-limited some searches, so PR discovery also used the all-state PR listing and changelog references. Ruled out astral-sh/uv#16104 (adding index wheel hashes to pip compile output), astral-sh/uv#23488 and astral-sh/uv#23489 (cached index metadata sidecars), astral-sh/uv#14883 and astral-sh/uv#14993 (missing wheel hashes from a local Simple index), astral-sh/uv#18778 and astral-sh/uv#18786 (enforcing a declared direct-URL hash during pip install), and astral-sh/uv#23816 (build dependency hash checks).
