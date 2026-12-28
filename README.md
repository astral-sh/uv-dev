# Unable to install package with long `.dev` suffix

Issue: astral-sh/uv#24230

Classification: duplicate

## Summary

The reporter ran `uv pip install kicad-python-nightly==0.10.0.dev2026122715251800000402` on macOS 26 with uv 0.14.0 and Python 3.15.3. uv rejected the exact pin during parsing because the numeric part of the development suffix exceeds `18446744073709551614`. The reporter says the same pin installs with pip. PyPI lists the exact release, uploaded on December 27, 2026. [PyPI release](https://pypi.org/project/kicad-python-nightly/0.10.0.dev2026122715251800000402/)

astral-sh/uv#9572 is the open discussion for oversized `.dev` numbers. astral-sh/uv#8271 and astral-sh/uv#11790 document earlier cases, and astral-sh/uv#17985 explains the ceiling in the current error.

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

## Search scope

Searched open and closed issues and open, closed, and merged pull requests for the exact parse error, both numeric bounds, the package, and the reported suffix. Broadened the symptom searches to pinned installs, development releases, and long version numbers. Separately checked the compatibility label, PEP 440 version parsing, `u64` overflow, arbitrary precision, and potential fixes referencing the earlier issues. Followed the issue history and checked parser changes and the uv 0.14.0 source. Ruled out astral-sh/uv#11738, which changed wheel-cache filenames, and astral-sh/uv#23890, which only corrected comments in the development release parser.
