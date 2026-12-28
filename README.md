# Confirm the authorised Authenticode signer for Windows release binaries

Issue: astral-sh/uv#24232

Classification: question

## Summary

The reporter sees valid, timestamped Authenticode signatures on `uv.exe`, `uvx.exe`, and `uvw.exe` in the official uv 0.14.0 `uv-x86_64-pc-windows-msvc.zip` archive. They want Astral to confirm that `OpenAI OpCo, LLC` is the authorized publisher, clarify whether the subject will stay stable across releases, and publish the subject so organizations can use it in publisher-based allowlists.

astral-sh/uv#10336 and astral-sh/uv#21447 cover the rollout of Windows release signing. astral-sh/uv#18967 reports the same publisher in a Windows App Control discussion about executable metadata. The official 0.12.12 and 0.14.0 x64 archives have the same publisher subject under different Microsoft issuers.

## Draft response

Yes. `OpenAI OpCo, LLC` is the expected Authenticode publisher for `uv.exe`, `uvx.exe`, and `uvw.exe` in the official uv 0.14.0 Windows x64 archive. Our release workflow checks the full signer subject and requires a valid, timestamped signature. The 0.12.12 archive carries the same publisher subject under a different Microsoft issuer.

We haven’t published a commitment to keep that subject stable across future releases. For your allowlist, verify the signature and full signer subject for each version you deploy. The documentation follow-up is to publish the expected subject and explain how publisher changes will be announced.

## Classification

The primary request is confirmation of the authorized Windows publisher and its expected stability. The official 0.14.0 x64 binaries carry the reported publisher, and the release workflow checks the configured publisher before publication. Publishing the subject would support the clarification, and no signing defect or existing thread tracking the same request was found.

## Related

- astral-sh/uv#10336 (closed) — Sign published executables for Windows. The original Windows release-signing request covers Azure Artifact Signing, timestamping, and enterprise allowlisting. A maintainer confirmed signing shipped in 0.12.12. The discussion predates the request to confirm the deployed publisher and document its stability.
- astral-sh/uv#21447 (merged) — Publish signed macOS and Windows release artifacts. This PR connected the signing workflow exercised in dry runs to production publication before 0.12.12. It establishes when official releases began shipping signed artifacts and leaves publisher identity and continuity to the release configuration and policy.
- astral-sh/uv#18967 (closed) — Add Windows executable Metadata and Code Signing to uv.exe. A follow-up reports seeing the same OpenAI publisher when setting Windows App Control rules. It requests executable product metadata so the rule can be scoped to uv, a different request from confirming or documenting the authorized signer.

## Supporting evidence

- The 0.12.12 release notes say the Windows executables in release archives and the `uv` and `uv_build` wheels have timestamped Authenticode signatures from Azure Artifact Signing. The notes identify publisher-based allowlisting as a use for these signatures. [uv 0.12.12 release notes](https://github.com/astral-sh/uv/releases/tag/0.12.12)
- The two official Windows x64 ZIPs matched the SHA-256 digests in GitHub release metadata. Each of the three executables in both ZIPs contained the code-signing subject `CN="OpenAI OpCo, LLC", O="OpenAI OpCo, LLC", L=San Francisco, S=California, C=US`. The Microsoft issuer common name was `Microsoft ID Verified CS AOC CA 04` in 0.12.12 and `Microsoft ID Verified CS EOC CA 03` in 0.14.0. These checks covered archive digests and embedded certificate metadata. GitHub lists attestations for the 0.14.0 ZIP, but local GitHub attestation verification did not complete. [uv 0.12.12 release](https://github.com/astral-sh/uv/releases/tag/0.12.12) · [uv 0.14.0 release](https://github.com/astral-sh/uv/releases/tag/0.14.0)
- The tagged 0.14.0 release workflow signs and assembles the Windows archives before publication. Its pinned Windows signing action uses Azure Artifact Signing and invokes the native verifier, which requires `Get-AuthenticodeSignature` to return `Valid`, requires a timestamp certificate, and compares the signer subject to the release configuration. The expected identity for the published release follows from those checks and the published artifacts. The workflow takes the expected subject as a configurable input, and the release notes give no commitment to keep it stable. [v0.14.0 release workflow](https://github.com/astral-sh/uv/blob/0.14.0/.github/workflows/release.yml) · [v0.14.0 signing workflow](https://github.com/astral-sh/uv/blob/0.14.0/.github/workflows/sign-release-binaries.yml) · [Pinned Windows signature verifier](https://github.com/astral-sh/github-actions/blob/672453c871ea2430f8d250a92f90aecae9a88d24/sign-windows/verify-signatures.ps1)

## Search scope

Searched open and closed issues and open, closed, and merged PRs for Authenticode, Azure Artifact Signing, the exact publisher and issuer, the Windows archive and executable names, and 0.12.12 and 0.14.0. Conceptual searches covered release code signing, certificate subjects, publisher identity, allowlisting, App Control, and documentation. Followed maintainer comments, issue timelines, and tagged release history to the production signing change. Ruled out astral-sh/uv#18280 as an unmerged signing prototype, astral-sh/uv#22627 and astral-sh/uv#22648 as a macOS program-identifier change, and astral-sh/uv#22869 as unsigned uv-managed CPython. The two ZIPs matched GitHub's published digests. Local GitHub attestation verification did not complete.
