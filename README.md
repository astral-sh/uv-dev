# Relocking a rebuilt wheel retains its original hash

**Issue** astral-sh/uv#24024

**Classification** bug

## Summary

When a wheel is replaced at the same path or direct URL with the same filename and version, `uv lock --no-cache` can write dependency metadata and a resolved dependency graph from the replacement while retaining the first wheel's SHA-256. A subsequent `uv sync --no-cache` rejects the replacement with `Hash mismatch`. If only the code changes, `uv lock --check --no-cache` succeeds and sync still rejects the replacement.

The reporter saw this on uv 0.13.17 with Python 3.12 on macOS arm64. Both behaviors reproduced on Linux x86_64 with uv 0.13.12 and CPython 3.12.3, for both a local path and a direct HTTP URL.

## Classification

Keeping a locked wheel's digest during an ordinary relock is intentional behavior covered by astral-sh/uv#22083. The correctness issue is that the relock can combine the replacement wheel's dependency metadata with the original wheel's digest. In the code-only case the lockfile remained byte-for-byte unchanged, and sync enforced the original digest as expected. An explicit upgrade authorizes a replacement and records its digest.

## Reproduction

Used the installed uv 0.13.12 on Linux x86_64 with CPython 3.12.3. The parent regression tests also reproduced the behavior on a Linux debug build of the uv 0.13.17 checkout.

A temporary HTTP server on `127.0.0.1` served a Simple index containing two synthetic wheels for `leaf`, versions 1.0.0 and 2.0.0. A standalone project depended on `loc-pkg` 1.0.0 through a relative path to `loc_pkg-1.0.0-py3-none-any.whl`. The direct URL variant used the same project configuration with `url = "http://127.0.0.1:<port>/<case>/loc_pkg-1.0.0-py3-none-any.whl"` in place of `path`, with the synthetic wheel served at that URL. Neither source supplied a hash fragment.

```toml
[project]
name = "demo"
version = "0.1.0"
requires-python = ">=3.10"
dependencies = ["loc-pkg"]

[tool.uv]
package = false

[[tool.uv.index]]
name = "fixture"
url = "http://127.0.0.1:<port>/simple/"
default = true

[tool.uv.sources]
loc-pkg = { path = "loc_pkg-1.0.0-py3-none-any.whl" }
```

For each source, build an initial wheel with `Requires-Dist: leaf==1.0.0` and a module containing `REV = 1`. Run the first lock command below, then replace the wheel in place. In the metadata variant, set `REV = 2` and `Requires-Dist: leaf==2.0.0`. In a fresh project for the code-only variant, set `REV = 2` and leave `Requires-Dist` unchanged. In both variants the archive SHA-256 changes.

```console
$ uv lock --no-cache
# Replace the wheel at the same path or URL.
$ uv lock --check --no-cache
$ uv lock --no-cache
$ uv sync --no-cache
$ uv sync --locked --no-cache
```

| Wheel replacement | `lock --check --no-cache` before relocking | `lock --no-cache` | Both sync commands |
| --- | --- | --- | --- |
| Changed code and `Requires-Dist` | Exit 1 and reports changed requirements | Exit 0. The resolved `leaf` and the wheel's recorded `requires-dist` change to 2.0.0. `wheels[].hash` stays at the original SHA-256. | Exit 1 with `Hash mismatch` |
| Changed code only | Exit 0 | Exit 0. The lockfile stays byte-for-byte unchanged. | Exit 1 with `Hash mismatch` |

For all four cases, the sync error reported the first wheel's SHA-256 as expected and the replacement's SHA-256 as computed. `uv lock --refresh` preserved the old digest and the following `uv sync` still failed on the tested version, which differs from the reporter's observation. `uv lock --upgrade` recorded the replacement digest and `uv sync` succeeded. Both controls gave the same results with `--no-cache`. For the local-path metadata case, `uv sync --upgrade-package loc-pkg --no-cache` also recorded the replacement digest and installed successfully.

The original `lock_wheel_path_relock_hash_mismatch` test in `crates/uv/tests/lock/lock.rs` replaces a local wheel with one whose package data differs and whose dependency metadata stays the same. It changes the project's Python requirement to force a relock and originally expected that relock to succeed with the old digest. Frozen sync rejected the replacement, and a targeted upgrade recorded the new digest.

## Fix

Lockfile validation and fresh resolution could take the wheel's dependency metadata from a metadata-only read, while resolution still carried the digest from the existing lock. Verify local and direct HTTP URL wheels against their locked digests before accepting their metadata. This applies when checking a lockfile and when a project change forces resolution. A hash mismatch stops relocking before it can write the replacement dependencies.

An explicit upgrade still releases the selected wheel's locked digest. That allows uv to record the new digest and dependency graph together. The fix uses the existing full-wheel verification and caching paths.

Updated both parent regressions from astral-sh/uv-dev#3679 in `crates/uv/tests/lock/lock.rs`. The local-path test checks a code-only replacement through lock validation and forced resolution, retains frozen sync's mismatch assertion, and verifies the targeted upgrade. The direct URL test checks that replacing the wheel with different dependencies fails relocking, then verifies that an explicit upgrade records the new dependency and digest and that locked sync installs them. Both tests assert that rejected relocks leave the original lockfile intact.

### Validation

- Both parent tests passed with their original expectations. With the new expectations and the original production code, both failed because relocking still succeeded.
- `cargo test --locked -p uv --test lock lock_wheel_` passed seven tests, including both updated regressions and existing file URL, direct URL, Git, and registry wheel coverage.
- `cargo test --locked -p uv --test lock relock_hash_mismatch` passed four tests, including the related source archive cases.
- `cargo test --locked -p uv --test sync hash_mismatch` passed both existing sync checks for mismatched source archives.
- An independent local-path reproduction with changed `Requires-Dist` failed relocking with a hash mismatch and preserved the previous lockfile. A targeted upgrade wrote the replacement digest, and locked sync installed the new resolution.
- `cargo +stable fmt --all -- --check` and `git diff --check` passed.

## Related

- astral-sh/uv#22083 (merged) shipped in uv 0.12.22 and added the local-wheel relock test described above. It preserves hash checking for requirements outside the requested upgrade.
- astral-sh/uv#475 (closed) concerned revalidation of an installed or cached remote URL distribution after replacement. The maintainer closed it after checking cache revalidation with `--refresh` and `--no-cache`.
- astral-sh/uv#23946 (merged) shipped in uv 0.13.17 and honors explicit hash fragments on local archive URLs during resolution. These fixtures use wheel hashes recorded by the initial lock.

## Prior search scope

The earlier triage searched open and closed issues, all pull request states, and the uv 0.12.22 and 0.13.17 changelogs. It found no prior fix or active tracker for mixing the replacement metadata with the original wheel digest. Related work also considered index wheel hashes in pip compile output (astral-sh/uv#16104), cached index metadata sidecars (astral-sh/uv#23488 and astral-sh/uv#23489), absent index wheel hashes (astral-sh/uv#14883 and astral-sh/uv#14993), declared direct URL hashes during pip install (astral-sh/uv#18778 and astral-sh/uv#18786), and build dependency hash checks (astral-sh/uv#23816).

Pull request: https://github.com/astral-sh/uv-dev/pull/3680
