# Lockfile refresh for serde_json (RUSTSEC-2026-0649, -0650, -0659) and bit-vec (GHSA-h4f4-f333-vh4h)

**Issue** astral-sh/uv#24241

**Classification** enhancement

## Summary

The reporter asks uv to pick up patched Rust crates for three RustSec advisories and one GitHub security advisory. Both dependency pins are present in uv 0.14.0 and on `main`.

Renovate is tracking serde_json 1.0.157 in astral-sh/uv#2658. The bit-vec update depends on the unreleased rcgen change in rustls/rcgen#475, which picks up the yasna release from qnighy/yasna.rs#82. Two older uv PRs introduced the current pins.

## Draft response

The versions you listed are in `Cargo.lock` on `main` and in uv 0.14.0. You can follow the `serde_json` 1.0.157 update in astral-sh/uv#2658. It fits our current dependency requirement and covers all three RustSec advisories.

For `bit-vec`, the latest `rcgen` release, 0.14.12, still uses `yasna` 0.6. Once `rcgen` publishes a release that includes rustls/rcgen#475, the next step is to update `rcgen` and verify that `Cargo.lock` resolves `bit-vec` 0.10 or later. If that change ships in `rcgen` 0.15, the update will also need a manifest change.

## Classification

The report identifies advisory-affected versions in Cargo.lock and requests dependency maintenance. An impact on uv at runtime remains unverified. The dashboard covers the serde_json bump. Its pending rcgen bump still leaves yasna on 0.6, so the bit-vec update remains a separate maintenance request.

## Related

- astral-sh/uv#2658 (open issue) — Renovate lists the exact serde_json 1.0.157 lockfile update under Pending Status Checks. The pending rcgen 0.14.12 update still requires yasna 0.6, so it leaves the bit-vec update outstanding.
- rustls/rcgen#475 (merged pull request) — This is the upstream change that lets rcgen resolve bit-vec 0.10 through yasna 0.7. It merged on December 25, after the latest published rcgen release, 0.14.12.
- qnighy/yasna.rs#82 (merged pull request) — This updates yasna's optional bit-vec requirement from 0.9.1 to 0.10.0 for the reported advisory. The maintainer confirmed publication of yasna 0.7.0 on December 24.
- astral-sh/uv#23347 (merged pull request) — This Renovate PR introduced the serde_json 1.0.154 pin that is still in uv 0.14.0 and main. The requested patched version is 1.0.157.
- astral-sh/uv#22024 (merged pull request) — This Renovate PR introduced the current rcgen 0.14.10 pin. That release still requires yasna 0.6.

## Supporting evidence

- The workspace `Cargo.lock` on `main` and at tag `0.14.0` pins `serde_json` 1.0.154 and records `rcgen` 0.14.10 → `yasna` 0.6.0 → `bit-vec` 0.9.1. These entries are in uv’s Rust workspace lockfile. [Main lockfile](https://github.com/astral-sh/uv/blob/main/Cargo.lock) · [Release lockfile](https://github.com/astral-sh/uv/blob/0.14.0/Cargo.lock)
- RustSec marks RUSTSEC-2026-0649 and RUSTSEC-2026-0650 patched in `serde_json` 1.0.157 and RUSTSEC-2026-0659 patched in 1.0.156. The workspace’s `serde_json` requirement allows 1.0.157, so a targeted lockfile update is sufficient for that part. [Workspace manifest](https://github.com/astral-sh/uv/blob/main/Cargo.toml) · [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html) · [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html) · [RUSTSEC-2026-0659](https://rustsec.org/advisories/RUSTSEC-2026-0659.html)
- GHSA-h4f4-f333-vh4h lists `bit-vec` 0.10.0 as the patched release. `yasna` 0.7.0, published December 24, updates its optional `bit-vec` dependency to 0.10. The latest published `rcgen`, 0.14.12, still requires `yasna` 0.6. Upstream `main` requires `yasna` 0.7 and declares `rcgen` 0.15.0, which is outside uv’s current `rcgen` requirement. [Bit-vec advisory](https://github.com/contain-rs/bit-vec/security/advisories/GHSA-h4f4-f333-vh4h) · [Yasna release](https://crates.io/crates/yasna/0.7.0) · [Released rcgen workspace manifest](https://github.com/rustls/rcgen/blob/v0.14.12/Cargo.toml) · [Rcgen main manifest](https://github.com/rustls/rcgen/blob/main/rcgen/Cargo.toml)
- Upstream rcgen notes that it leaves the optional yasna feature for `bit-vec` disabled. Whether the advisory has any effect in a uv release binary remains unverified. See rustls/rcgen#475.

## Search scope

Searched open and closed issues and open, closed, and merged PRs in astral-sh/uv by each advisory ID, crate name, pinned and fixed versions, and the rcgen–yasna dependency path. Broader searches covered Cargo.lock refreshes, Rust dependency updates, advisories, and upstream release blockers. Checked Renovate branch histories, recent PR titles and bodies, and the dashboard. Followed the upstream PRs and checked their release status. Ruled out astral-sh/uv#23280 and astral-sh/uv#23465 because they cover earlier refreshes for other crates, and astral-sh/uv#23279 and astral-sh/uv#24229 because their upstream blocker and proposed fix concern reqsign and rsa.
