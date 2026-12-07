# Move to an rsa >= 0.10 (RUSTSEC-2023-0071) once reqsign supports it

Issue: astral-sh/uv#23279

Classification: enhancement

## Summary

The reporter requests adopting a reqsign release that supports rsa >=0.10 to clear RUSTSEC-2023-0071 / CVE-2023-49092 from uv's Rust dependency graph. They report scanner findings for uv 0.13.9 and main and identify cloud endpoint authentication as the relevant subsystem. No existing uv discussion was found that tracks this RSA upgrade.

The checkout still locks rsa 0.9.10 through reqsign 0.20.7, including reqsign-core 3.3.2, reqsign-google 3.2.0, and reqsign-azure-storage 3.3.0. RustSec lists >=0.10.0 as patched. Upstream support is now available: reqsign 0.21.0 was released on November 30, 2026, with an RSA 0.10 backend. uv's current reqsign 0.20 requirement excludes 0.21, so adoption requires a manifest and API update. Removal of rsa 0.9.x has not yet been verified in a resolved uv lockfile.

Repository member woodruffw assesses exploitation through uv as unlikely, citing the distinction between decryption oracles and uv’s RSA signing paths, apparent signature blinding, and limited opportunity for an attacker to repeatedly trigger the operation. This is a qualified maintainer assessment, not an independently verified finding that uv is unaffected.

## Maintainer disposition

On November 17, 2026, before the compatible upstream release, woodruffw expected uv to receive the version bump through its dependency and saw no separate uv fix to pursue at that time. They advised users of paid security scanners to report the finding to their vendor as a false positive, based on their preliminary exploitability assessment. GitHub records astral-sh/uv#23279 as closed as not planned on November 17. The December 7 follow-up asks maintainers to reconsider it or include the migration in the next reqsign bump; the supplied discussion contains no decision on that request.

Source: woodruffw, repository member, November 17, 2026; comment 6957093275 on astral-sh/uv#23279. https://github.com/astral-sh/uv/issues/23279#issuecomment-6957093275

## Classification

This requests a dependency upgrade, now possible with the upstream release, so enhancement fits. The affected dependency's presence and advisory are confirmed, but the inspected evidence does not establish a uv correctness defect or a reachable timing attack through uv. This classification does not treat the advisory as harmless. No equivalent uv tracker was found, and the historical JWT advisory and earlier reqsign updates concern different problems. There is no evidence of a previously fixed RSA problem returning.

## Maintainer assessment of exploitability

In astral-sh/uv#23279, repository member woodruffw states that they do not think the issue is exploitable through uv. They explain that Marvin-style attacks generally target decryption with PKCS#1 v1.5 padding as an oracle, whereas uv’s relevant paths sign with RSA keys and, to their understanding, use blinded signatures. They also identify a separate constraint: an attacker needs to repeatedly drive the oracular signing or decryption operation, for which they believe uv offers limited opportunity.

The comment is tentative, including the observation about blinding. The signing implementation and attacker-controlled repetition have not been independently verified in this investigation. Record this as the maintainer’s preliminary risk assessment rather than a confirmed non-applicability determination. It does not change the confirmed dependency inventory or the request to adopt a compatible reqsign release.

Source: woodruffw, repository member, November 17, 2026; comment 6957056349 on astral-sh/uv#23279. https://github.com/astral-sh/uv/issues/23279#issuecomment-6957056349

## Related

- apache/reqsign#941 — merged on November 20, 2026. This upstream pull request raised the RSA requirement from 0.9.2 to 0.10.0. The published reqsign 0.21.0 release and its backend dependency metadata establish that uv has an upstream version to migrate to.
- astral-sh/uv#18287 — closed issue, “jsonwebtoken Rust crate (9.3.1) in Cargo.lock is affected by CVE-2026-25537”. Closest historical parallel: scanners detected a transitive cryptographic dependency through reqsign-google, and a major dependency update required upstream support. A maintainer explained that the JWT vulnerability affected decoding while uv's dependency used encoding. That conclusion applies to the JWT advisory and cannot establish the impact of this RSA advisory. It is not the same request.
- astral-sh/uv#22925 — merged pull request, “Update Rust crate reqsign to v0.20.7”. Merged October 26, 2026; its release notes list the reqsign component versions now present in the checkout. It predates the reporter's claimed November RSA release and does not upgrade rsa to 0.10. It is historical dependency-update context, not an RSA fix or duplicate tracker.

## Supporting evidence

- `Cargo.toml:255` enables reqsign's AWS, Azure, Google, and default-context features. `Cargo.lock:3848` locks reqsign 0.20.7; entries beginning at lines 3899, 3931, and 3966 list rsa under the Azure, core, and Google components. `Cargo.lock:4156` locks rsa 0.9.10.
- `crates/uv-auth/src/providers.rs:62` onward configures reqsign signers for UV_S3_ENDPOINT_URL, UV_GCS_ENDPOINT_URL, and UV_AZURE_ENDPOINT_URL. This supports the reported subsystem connection. It does not show that all three providers use RSA on every request or establish exploitability, key recovery, or the reporter's claim about every scanned binary.
- The RustSec advisory at https://github.com/RustSec/advisory-db/blob/main/crates/rsa/RUSTSEC-2023-0071.md describes private-key recovery through timing side channels and lists >=0.10.0 as patched, citing constant-time mitigations and migration to crypto-bigint.
- The Apache reqsign 0.21.0 release notes document the move to a `CryptoProvider` selected through `Context`. The crates.io index confirms that `reqsign-core` 4.0.0 has no `rsa` dependency and that `reqsign-crypto-rustcrypto` 1.0.0 requires `rsa ^0.10.0` when its `rsa` feature is enabled. The published reqsign 0.21.0 source shows that the AWS, Google, and Azure `default_signer` constructors now take a `Context` argument.
- The timeline for astral-sh/uv#18287 points to merged astral-sh/uv#17935 and closed alternative astral-sh/uv#18672. The latter repeats the JWT upgrade and contains a maintainer comment referring back to the decoding-versus-encoding explanation. These are historical JWT discussions, not an RSA fix.

## Migration scope

The checkout's workspace manifest specifies reqsign `0.20.0` with default features disabled. The 0.21 migration needs a manifest change and an explicit crypto provider. For the upstream default RustCrypto backend, enable `default-crypto` alongside `default-context` and the existing AWS, Azure, and Google features, and pass a context to the signer constructors.

Direct Rust references in the checkout are confined to `crates/uv-auth/src/providers.rs` (the three provider constructors) and `crates/uv-auth/src/credentials.rs` (signing integration, test credential providers implementing `ProvideCredential`, and signer tests). Review both files for compatibility with reqsign 0.21; no migration was built or tested for this handoff.

## Search scope and excluded candidates

The report was separated into: (1) rsa 0.9.10 and the exact advisory/CVE identifiers; (2) adopting rsa >=0.10 through reqsign and its named component crates; (3) cloud endpoint signing and the claimed upstream compatibility blocker; and (4) scanner findings in distributed binaries. Searches of astral-sh/uv used the authenticated gh CLI across open and closed issues and open, closed, and merged pull requests.

Literal searches covered RUSTSEC-2023-0071, CVE-2023-49092, GHSA-c38w-74pg-36hr, rsa, reqsign, and reqsign-core. Conceptual searches covered Marvin, timing side channels, vulnerable dependencies, security dependencies, scanners/binaries, endpoint vulnerabilities, signing security, and the security label. Searches without specific package versions checked the underlying advisory and dependency-maintenance concerns. Fix-oriented searches explicitly included closed/merged rsa 0.10 and reqsign pull requests. Indexed PR searches returned no matching results, so referenced historical PRs were fetched directly and their discussion inspected.

astral-sh/uv#22906 was inspected and ruled out as the same request: its reqsign-core 3.3.2 update addressed broken PPC32 code in the mea dependency, replaced by asyncband; its maintainer comment links astral-sh/uv#22925. astral-sh/uv#22273 was inspected and ruled out: it concerns silent Google identity fallback after a credential configuration parsing failure, not RSA versions or timing attacks. astral-sh/uv#2658 contains a reqsign dependency inventory but no specific RSA upgrade tracker. The JWT issue's referenced update PRs were followed to distinguish their earlier fix from the current request.

## Next step

Maintainers can now evaluate adopting reqsign 0.21 as part of the next dependency bump. If adopted, verify the AWS, Azure, and Google signing paths and confirm that the resolved lockfile contains no rsa 0.9.x. The release does not change the earlier, qualified assessment of exploitability in uv or establish when uv will adopt it.
