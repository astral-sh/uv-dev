# Update aws-lc-rs to 1.18.1+ and aws-lc-sys to 0.45.0+ (GHSA-xv35-xp83-5wrf)

Issue: astral-sh/uv#23465

Classification: enhancement

Status: closed as not planned on December 3, 2026.

## Summary

The reporter asks for a targeted refresh of uv's Rust lockfile so dependency scanners stop flagging GHSA-xv35-xp83-5wrf. The uv 0.13.10 tag and `main` both still pin `aws-lc-rs` 1.18.0 and `aws-lc-sys` 0.44.0. No existing item was found that tracks this advisory or updates both crates to patched versions. The closest precedents are scanner-driven reports about other transitive dependencies, including a merged lockfile-only update for `rustls-webpki`.

The reporter also requests a separate `url` 2.5.8 → 2.5.9 lockfile update for RUSTSEC-2026-0592. The Dependency Dashboard already lists that bump; the source reviewed did not show uv calling the affected API.

## Maintainer decision

The maintainer assessed that uv does not use the AWS-LC PKCS#7 path affected by GHSA-xv35-xp83-5wrf and recommended reporting scanner alerts to the vendor as false positives for uv. This concerns reachability in uv, not whether the pinned library versions are affected upstream. The issue was closed as not planned, and `main` still pinned `aws-lc-rs` 1.18.0 and `aws-lc-sys` 0.44.0 at the time of the status check. The reply did not address the separate `url` advisory; `main` still pinned `url` 2.5.8.

## Draft response

Historical triage draft, retained for context. The maintainer decision supersedes its proposed next step.

Thanks for checking reachability. uv 0.13.10 and `main` still pin `aws-lc-rs` 1.18.0 and `aws-lc-sys` 0.44.0, both listed in the advisory. The dependency code we checked does not use the affected streaming decryption path, so the scanner finding does not establish a vulnerability in uv. The next step is a routine, targeted `Cargo.lock` refresh and verification that it picks up both patched crates. A manifest change does not appear necessary, and no release is confirmed for the bump.

## Classification

This is an enhancement: the upstream vulnerability and the affected dependency pins are confirmed, but the source reviewed does not show uv reaching the affected decryption path, and the report describes scanner findings rather than incorrect uv behavior. The requested work is a routine dependency refresh, not a demonstrated uv bug or regression. No existing issue or pull request tracks the original AWS-LC update.

## Related

- astral-sh/uv#19236 (closed issue) — A scanner flagged `rustls-webpki` in uv binaries. A maintainer explained that the reported CRL path did not appear to be used by uv and linked the routine bump. This concerns a different crate and advisory, GHSA-82j2-j2ch-gfr8.
- astral-sh/uv#19253 (merged pull request) — The bump linked from astral-sh/uv#19236 updated `rustls-webpki` to 0.103.13 in `Cargo.lock` only. It is a precedent for the form of the requested change, not a fix for the AWS-LC advisory.
- astral-sh/uv#22936 (closed issue) — Aikido flagged `quinn-proto`, `zerovec-derive`, and `zerovec`. Maintainers distinguished lockfile presence from reachable code and said the versions could be updated during periodic maintenance. It does not request an AWS-LC update.

## Evidence

- AWS's advisory GHSA-xv35-xp83-5wrf (CVE-2026-134056), published November 23, 2026, lists the pinned versions as affected and identifies `aws-lc-rs` 1.18.1 on the 1.18 line and `aws-lc-sys` 0.45.0 as patched. It concerns repeated padded-block streaming decryption, not ordinary TLS use merely because AWS-LC is present.
- The uv 0.13.10 release was published November 24, 2026. Its tagged `Cargo.lock` and the `main` lockfile checked on November 30, 2026 list `rustls` 0.23.46, `rustls-webpki` 0.103.16, and `quinn-proto` 0.11.18 as the only direct dependents of `aws-lc-rs`. Only `aws-lc-rs` depends directly on `aws-lc-sys`.
- The locked crates' published sources did not show use of `StreamingDecryptingKey` or direct calls to `EVP_DecryptUpdate`. Rustls's CBC ticket code uses the one-shot `PaddedBlockDecryptingKey::decrypt` API. The lockfile alone does not establish which code is compiled or reachable, and the report's claim about scanner coverage across binaries was not independently verified.
- The published manifests allow the patched version: `rustls` and `rustls-webpki` accept `aws-lc-rs` 1.18.1 under `^1.18`, and `quinn-proto` accepts it under `^1.9`. `aws-lc-rs` 1.18.1 declares `aws-lc-sys` 0.45.0 for the non-FIPS backend. If a future lockfile refresh is pursued, `cargo update -p aws-lc-rs --precise 1.18.1` is a targeted starting point; verify that both resolved versions are patched and the diff is limited to the refresh. The update was not run during triage.

## Separate `url` update

- **Affected and fixed versions:** The `0.13.10` tag and `main` both pin `url` 2.5.8. RUSTSEC-2026-0592 / GHSA-hrj5-67jp-wqp9 covers a stack overflow in `Url::origin()` (also called by `url::quirks::origin()`) when processing deeply nested `blob:` URLs. Version 2.5.9, published November 20, 2026, contains the fix from servo/rust-url#1186.
- **Reachability:** A source check of the tagged uv crates and locked `reqwest` 0.13.5, `axoasset` 2.0.1, `axoupdater` 0.10.3, and `schemars` 1.2.3 found no references to the affected calls. `reqwest` does have `blob:` handling gated to `wasm32`, but it does not call the affected APIs. The reporter reports scanner findings on uv binaries; no uv crash or reachable path was established, and scanner coverage across binaries was not independently verified.
- **Status and next step:** On November 30, 2026, the Dependency Dashboard at astral-sh/uv#2658 listed “Update Rust crate url to v2.5.9” under Pending Status Checks. No matching pull request or `renovate/url` branch was found. The workspace's `url` requirement accepts 2.5.9, so a lockfile-only refresh appears sufficient. Check whether the pending Renovate update has opened before preparing a separate patch. No update or runtime reproduction was performed.

## Search scope

Checked open and closed issues and open, closed, and merged pull requests. Searched the GHSA and CVE IDs, both crate names and version pairs, `StreamingDecryptingKey`, and padded-block streaming decryption. Separately searched for scanner and reachability reports, TLS dependency bumps, and Cargo/Renovate lockfile maintenance. Followed maintainer comments and linked fixes, and checked recent pull requests, `Cargo.lock` history, `main`, and the 0.13.10 release tag.

Ruled out the Dependency Dashboard (astral-sh/uv#2658), which does not list this update. The AWS-LC issues astral-sh/uv#22830 and astral-sh/uv#21743 and the related pull request astral-sh/uv#22865 concern RNG aborts on HTTPS connections, not the advisory's decryption path. The FIPS proposal astral-sh/uv#23282 adds an opt-in backend and leaves `aws-lc-rs` on 1.18.0. The request astral-sh/uv#21177 and its cited precedent astral-sh/uv#20025 address separate QUIC advisories.
