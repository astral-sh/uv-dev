# Confirm the authorised Authenticode signer for Windows release binaries

Issue astral-sh/uv#24232

## Summary

The reporter observed valid, timestamped Authenticode signatures from `OpenAI OpCo, LLC` on `uv.exe`, `uvx.exe`, and `uvw.exe` in the official uv 0.14.0 Windows x64 ZIP. They want a maintainer to confirm the publisher for release binaries, clarify whether the subject is expected to remain stable, and publish the subject for publisher-based allowlisting.

## Classification

Question about release signing and documentation. The published 0.14.0 Windows x64 archive and its release workflow support confirming `OpenAI OpCo, LLC` as the expected publisher for that release. The workflow takes the expected subject as a configurable input. Any commitment to subject stability across future releases requires maintainer confirmation.

The tagged release workflow gates publication on signed artifact assembly. Its pinned Windows signing action signs with Azure Artifact Signing, then requires Windows `Get-AuthenticodeSignature` to return `Valid`, requires a timestamp certificate, and compares the full signer subject with the configured subject. [Tagged release workflow](https://github.com/astral-sh/uv/blob/0.14.0/.github/workflows/release.yml) · [Tagged signing workflow](https://github.com/astral-sh/uv/blob/0.14.0/.github/workflows/sign-release-binaries.yml) · [Pinned Windows signature verifier](https://github.com/astral-sh/github-actions/blob/672453c871ea2430f8d250a92f90aecae9a88d24/sign-windows/verify-signatures.ps1)

## Reproduction

**Reproducible.** On x86_64 Linux, `osslsigncode` 2.8 verified the Authenticode signatures and timestamp signatures on all three executables in both official `uv-x86_64-pc-windows-msvc.zip` archives. Both ZIPs matched their SHA-256 digests in GitHub release metadata. Windows-native trust status was untested locally. The installed PATH executable was uv 0.13.12 for Linux. The verification checks the Windows release files directly and requires no uv subcommand, Python, or project configuration. [uv 0.14.0 release](https://github.com/astral-sh/uv/releases/tag/0.14.0) · [uv 0.12.12 release](https://github.com/astral-sh/uv/releases/tag/0.12.12)

All six executables had the subject `CN="OpenAI OpCo, LLC", O="OpenAI OpCo, LLC", L=San Francisco, S=California, C=US`. The 0.14.0 issuer common name was `Microsoft ID Verified CS EOC CA 03`, matching the report. The 0.12.12 comparison used `Microsoft ID Verified CS AOC CA 04`. The verifier returned exit code 0 and reported `Timestamp Server Signature verification: ok` and `Signature verification: ok` for each executable.

The stock Linux CA bundle lacked the Microsoft Identity Verification Root Certificate Authority 2020. The successful run used the root downloaded separately from Microsoft's PKI repository and checked its thumbprint against that repository. The root was supplied as a temporary file to the verifier for both the signer and timestamp chains. [Microsoft PKI repository](https://www.microsoft.com/pkiops/docs/repository.htm) · [Microsoft Windows trust requirements](https://support.microsoft.com/topic/kb5022661-windows-support-for-the-azure-code-signing-program-4b505a31-fa1e-4ea6-85dd-6630229e8ef4)

Commands for both releases with `osslsigncode` 2.8 available locally:

```bash
set -euo pipefail
cd "$(mktemp -d "${TMPDIR:-/tmp}/uv-authenticode.XXXXXXXX")"
curl -q -fsSLo microsoft-root.crt 'https://www.microsoft.com/pkiops/certs/microsoft%20identity%20verification%20root%20certificate%20authority%202020.crt'
openssl x509 -inform DER -in microsoft-root.crt -out microsoft-root.pem
fingerprint=$(openssl x509 -in microsoft-root.pem -noout -fingerprint -sha1 | cut -d= -f2)
test "$fingerprint" = F4:00:42:E2:E5:F7:E8:EF:81:89:FE:D1:55:19:AE:CE:42:C3:BF:A2
archive=uv-x86_64-pc-windows-msvc.zip
for version in 0.14.0 0.12.12; do
  mkdir "$version"
  (
    cd "$version"
    curl -q -fsSLo "$archive" "https://github.com/astral-sh/uv/releases/download/$version/$archive"
    curl -q -fsSL "https://api.github.com/repos/astral-sh/uv/releases/tags/$version" |
      jq -er --arg archive "$archive" '.assets[] | select(.name == $archive) | (.digest | ltrimstr("sha256:")) + "  " + .name' |
      sha256sum -c
    unzip "$archive" uv.exe uvx.exe uvw.exe
    osslsigncode verify -CAfile ../microsoft-root.pem -TSA-CAfile ../microsoft-root.pem -in uv.exe
    osslsigncode verify -CAfile ../microsoft-root.pem -TSA-CAfile ../microsoft-root.pem -in uvx.exe
    osslsigncode verify -CAfile ../microsoft-root.pem -TSA-CAfile ../microsoft-root.pem -in uvw.exe
  )
done
```

## Related

- astral-sh/uv#10336 (closed) requested signing of published Windows executables for use cases including enterprise allowlisting. A maintainer confirmed that signing shipped in 0.12.12. The release notes identify Azure Artifact Signing and publisher-based allowlisting. [uv 0.12.12 release notes](https://github.com/astral-sh/uv/releases/tag/0.12.12)
- astral-sh/uv#21447 (merged) connected the signing workflow exercised in dry runs to production publication before 0.12.12.
- astral-sh/uv#18967 (closed) reports the same publisher in a Windows App Control discussion and requests executable product metadata to scope rules to uv.

## Search scope

The prior issue-context search covered Authenticode, Azure Artifact Signing, the exact signer and issuer, the Windows archive and executable names, the two release versions, and publisher identity, allowlisting, App Control, and documentation. It identified astral-sh/uv#18280 as an unmerged signing prototype, astral-sh/uv#22627 and astral-sh/uv#22648 as changes to macOS program identifiers, and astral-sh/uv#22869 as a report about unsigned uv-managed CPython.
