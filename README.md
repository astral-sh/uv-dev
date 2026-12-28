# Unable to install package with long `.dev` suffix

Issue: astral-sh/uv#24230

Classification: duplicate

## Summary

The reporter ran `uv pip install kicad-python-nightly==0.10.0.dev2026122715251800000402` on macOS 26 with uv 0.14.0 and Python 3.15.3. uv rejected the exact pin during parsing because the numeric part of the development suffix exceeds `18446744073709551614`. The reporter says the same pin installs with pip. PyPI lists the exact release, uploaded on December 27, 2026. [PyPI release](https://pypi.org/project/kicad-python-nightly/0.10.0.dev2026122715251800000402/)

astral-sh/uv#9572 is the open discussion for oversized `.dev` numbers. astral-sh/uv#8271 and astral-sh/uv#11790 document earlier cases, and astral-sh/uv#17985 explains the ceiling in the current error.

## Package-side workaround

The reporter says upstream will publish KiCad nightlies with shorter `.dev` numbers. PyPI confirms that `kicad-python-nightly==0.10.1.dev20261228185500403` was published on December 28, 2026. Its suffix is below uv 0.14.0’s numeric ceiling, so users who can move to that nightly can avoid the reported parse error. Verification covers publication and the numeric bound. [Shorter nightly release](https://pypi.org/project/kicad-python-nightly/0.10.1.dev20261228185500403/)

The reporter is comfortable closing astral-sh/uv#24230 and left it open for discussion of pip compatibility. The original pin still exercises the uv parser limit tracked in astral-sh/uv#9572.

## Draft response

The `.dev` number in this KiCad nightly release exceeds uv’s 64-bit version parsing limit, so `uv pip install` rejects the pin before dependency resolution. Please follow astral-sh/uv#9572 for updates on handling larger development version numbers. You can keep using `pip` for this exact pin in the meantime.

## Classification

astral-sh/uv#9572 already tracks the same rejection of numeric `.dev` identifiers that exceed uv’s 64-bit parser limit. The published KiCad nightly version supplies a new reproduction. Its suffix exceeds both the older limit and the limit in uv 0.14.0, so it hits the longstanding restriction.

## Related

- astral-sh/uv#9572 (open) — Package version identifier is limited to 18446744073709551615. The open discussion tracks development builds whose numeric `.dev` identifiers exceed uv’s 64-bit parser limit. It explicitly continues astral-sh/uv#8271 and gives another example of encoding a date and commit information in the development version.
- astral-sh/uv#8271 (closed) — package version identifier is limited to 18446744073709551615. An oversized `.dev` identifier hit the same numeric parser limit while uv read wheel metadata. Maintainers confirmed the 64-bit representation, and the reporter switched to Unix timestamps. The open follow-up is astral-sh/uv#9572.
- astral-sh/uv#11790 (closed) — uv can't install packages with very long version numbers. The same `uv pip install` parse failure occurred for an oversized numeric release component, with pip accepting the pin. The issue was closed as not planned and explicitly records that the limit remained.
- astral-sh/uv#17985 (merged) — Reject `u64::MAX` in version segments to prevent overflow. This change lowered the accepted ceiling by one to prevent overflow in version-range arithmetic, accounting for the bound shown in uv 0.14.0. The reported `.dev` number also exceeds the earlier ceiling.

## Supporting evidence

PEP 440 defines a development release suffix as `.dev` followed by a non-negative integer and specifies numeric ordering. The specification gives no 64-bit ceiling. [PEP 440 developmental releases](https://peps.python.org/pep-0440/#developmental-releases)

In the reported uv 0.14.0 commit, `parse_dev` calls `parse_number`, which parses the digits using checked `u64` arithmetic. An oversized value produces `NumberTooBig`. The same error is used for the reserved value `u64::MAX`, and the diagnostic prints `u64::MAX - 1` as the accepted ceiling. The reported value, `2026122715251800000402`, exceeds even `u64::MAX` (`18446744073709551615`). The version parser therefore rejects the requirement before any package lookup. [Development suffix parser](https://github.com/astral-sh/uv/blob/5fa93ac02c84eea0a6dd6eb672562b94d79a75a6/crates/uv-pep440/src/version.rs#L2234-L2247) · [Numeric limit](https://github.com/astral-sh/uv/blob/5fa93ac02c84eea0a6dd6eb672562b94d79a75a6/crates/uv-pep440/src/version.rs#L2289-L2306) · [Error message](https://github.com/astral-sh/uv/blob/5fa93ac02c84eea0a6dd6eb672562b94d79a75a6/crates/uv-pep440/src/version.rs#L2610-L2622) · [Checked arithmetic](https://github.com/astral-sh/uv/blob/5fa93ac02c84eea0a6dd6eb672562b94d79a75a6/crates/uv-pep440/src/version.rs#L2877-L2895)

The parser and publication were checked from source and package metadata. The successful pip installation is the reporter’s observation.

## Proposed implementation

A contributor on astral-sh/uv#24230 offered to widen the `.dev` component to `u128`, keep the other version components at their current widths, and update the cache format. The KiCad suffix fits in `u128`. The contributor is seeking maintainer feedback on that scope. In astral-sh/uv#8271, maintainers raised the cost of growing the version representation and discussed a separate representation for unusually large values.

The current parser uses the shared `u64` number parser for `.dev`. The full version representation stores `.dev` as `Option<u64>`. Version ordering uses `u64::MAX` to sort an absent development suffix after numeric suffixes within the same prerelease or post-release, and the `>V` range for a development version computes `dev + 1`. Widening the field would need to preserve that ordering and leave room for the range boundary. [Development suffix parser](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-pep440/src/version.rs#L2234-L2247) · [Full version representation](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-pep440/src/version.rs#L1525-L1556) · [Suffix ordering](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-pep440/src/version.rs#L2796-L2858) · [Exclusive lower bound](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-pep440/src/version_ranges.rs#L245-L252)

The Simple API cache stores `Version` in its `rkyv` metadata. A change to the archived layout would require checking cache versioning for that bucket and any other archives that embed `Version`. [Cached version metadata](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-client/src/registry_client.rs#L1869-L1888) · [Cache bucket versions](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-cache/src/lib.rs#L1378-L1386)

## Search scope

Searched open and closed issues and open, closed, and merged pull requests for the exact parse error, both numeric bounds, the package, and the reported suffix. Broadened the symptom searches to pinned installs, development releases, and long version numbers. Separately checked the compatibility label, PEP 440 version parsing, `u64` overflow, arbitrary precision, and potential fixes referencing the earlier issues. Followed the issue history and checked parser changes and the uv 0.14.0 source. Ruled out astral-sh/uv#11738, which changed wheel-cache filenames, and astral-sh/uv#23890, which only corrected comments in the development release parser.
