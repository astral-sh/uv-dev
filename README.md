# Attestations tracking issue

Issue: astral-sh/uv#23649

Classification: enhancement

## Summary

This issue tracks native Rust generation of PyPI Publish attestations in `uv publish`. The proposed stable behavior is to sign eligible uploads by default when no matching attestation is supplied, with `--attestations always` and `--attestations never` controlling generation. The tracker also records plans to move from P-256 to P-384 as an interim step and to serve Sigstore service keys from an Astral mirror.

astral-sh/uv#15618 is the original upload-side request. The open preview stack implements generation and controls in astral-sh/uv#23431 and astral-sh/uv#23428. Uploading existing attestation files already works; install-side verification is separate.

## Draft response

Let's use this issue to track the preview rollout, signature-format transition, and service-key mirror. astral-sh/uv#23431 covers generating attestations for Trusted Publishing uploads to PyPI and TestPyPI in preview, without replacing a PyPI Publish attestation that's already present. That addresses the generation request in astral-sh/uv#15618; it doesn't implement the install-time checks discussed in astral-sh/uv#9122. Please link the uv follow-ups for the P-384 transition and mirror here as they're opened.

## Classification

This is an enhancement tracker for a new capability and its rollout, not a report of incorrect behavior. astral-sh/uv#15618 already tracks the narrower request to generate attestations at upload time. Neither that request nor a single implementation PR covers the preview-to-default rollout, signature-format transition, and service-key mirror together. The original issue's cross-link to astral-sh/uv#9122 does not establish that publish-side work will resolve the install-side requests there.

## Related

- astral-sh/uv#15618 — **Open issue.** The original request for `uv publish` to generate PEP 740 attestations. A maintainer outlined the need for Rust Sigstore support and CLI controls; the reporter distinguished upload from the install-side discussion.
- astral-sh/uv#23431 — **Open PR.** Implements native signing and upload behind preview. Automatic signing targets Trusted Publishing uploads to PyPI and TestPyPI and skips a distribution with an existing PyPI Publish attestation.
- astral-sh/uv#23428 — **Open PR.** Defines `automatic`, `always`, and `never`. `never` skips generation but still permits existing attestation files to be uploaded, unlike `--no-attestations`.
- astral-sh/uv#23427 — **Open PR.** Registers the `pypi-attestations` preview feature; it does not enable stable signing by default.
- astral-sh/uv#23425 — **Open PR.** Exposes the native Sigstore signing result and Fulcio/Rekor verification material; it does not wire generation into `uv publish` or add the proposed key mirror.
- astral-sh/uv#16731 — **Merged PR.** Added collection and upload of existing PEP 740 attestation files on November 24, 2025. It explicitly did not generate attestations.
- astral-sh/uv#19489 — **Closed PR.** Earlier native generation proposal linked by a maintainer from the upload request. It was closed without merging on October 19, 2026; the closing comment says the approach had gone stale and the author wasn't happy with it.
- astral-sh/uv#9122 — **Open issue.** Primarily about displaying and enforcing publisher identity at lock/install time. A comment also requests publish-side generation, but the upload stack does not implement install-time verification.
- astral-sh/uv#23420 — **Merged PR.** Introduced per-statement ECDSA P-256 key generation in `uv-sigstore` on December 4, 2026, confirming the starting point for the proposed curve change.
- python/packaging.python.org#2224 — **Open upstream PR.** Proposes a v2 index-hosted attestation format requiring P-384 signatures. It is a format proposal, not a merged spec change or a uv implementation.

## Supporting evidence

- As of December 9, 2026, the individual PRs show that Fulcio certificate retrieval has merged in astral-sh/uv#23422, while the publish integration and its TestPyPI coverage in astral-sh/uv#23431 and astral-sh/uv#23432 are still open. That does not establish availability of native signing in a stable release.
- The stated stable default, P-384 migration, and Astral service-key mirror are plans, not completed work. No separate uv item tracking the mirror or P-384 implementation surfaced. The upstream format proposal does not establish post-quantum support.
- astral-sh/uv#19278 and astral-sh/uv#16871 concern missing GitHub Artifact Attestations for uv's own release binaries, not generating Python distribution attestations with `uv publish`.

## Post-MVP follow-ups

- **Consolidate cryptographic dependencies.** A maintainer proposed reducing the number of PEM and X.509 handlers. One longer-term option is to consolidate around `asn1`, `pem`, and PyCA's Rust X.509 implementation. No dependency choice has been made.
- **Serve the Sigstore trust root from the Astral mirror.** This clarifies the existing service-key mirror task. The maintainer expects fewer network round trips to The Update Framework (TUF) and less dependence on TUF's timeline for adopting stronger signing keys. These are design goals, not measured performance gains or an established security improvement.

## Search scope

Searched open and closed uv issues and open, closed, and merged PRs with authenticated GitHub CLI queries. Literal searches covered `uv publish`, PEP 740, `--attestations`, existing attestations, Sigstore, Fulcio, Rekor, P-256, P-384, and service keys. Conceptual searches covered Trusted Publishing provenance, sidecar upload, publisher identity and install-time verification, trust roots and key mirrors, and post-quantum signing. Followed issue comments and cross-references to find the earlier generation attempt and merged sidecar support, and checked PR states and branch dependencies for the preview stack. Keyword PR searches were sparse and some were rate-limited, so the results were supplemented with recent PR listings across states and direct PR lookups. The reported stack locator did not resolve; the individual PRs were verified separately.
