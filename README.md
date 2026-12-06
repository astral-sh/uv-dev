# JSON error messages from `uv publish` are ignored when `Content-Type` includes parameters (e.g. `charset=utf-8`)

Issue: astral-sh/uv#23579

Classification: bug

## Summary

In uv 0.13.13, a failed `uv publish` upload with a PyPI-style JSON error body shows the
`code` for `application/json`, but prints the raw body for `application/json; charset=utf-8`.
The closest open work covers the same header-matching mistake for RFC 9457 Problem Details,
not PyPI-style JSON. The original publish implementation already used the exact comparison.

## Draft response

Thanks for the reproduction. In uv 0.13.13, `uv publish` extracts `code` only when the entire
header value is `application/json`, so adding `charset=utf-8` makes it print the raw body.
astral-sh/uv#23577 addresses the same header-matching mistake for Problem Details, but doesn’t
change this path. The next step is to match the JSON media type case-insensitively and without
parameters, then add a publish test that checks that the parameterized response displays `code`.

## Classification

This is a bug in an existing upload diagnostic: the exact header comparison skips the intended
`code` extraction for parameterized or differently cased `application/json`. The same comparison
is present in the original publish implementation and in both uv 0.13.12 and 0.13.13; there is no
evidence of a previously fixed bug returning. The open Problem Details issue and patch target a
different payload and leave plain JSON extraction unchanged, so this is not a duplicate.

## Related

- astral-sh/uv#23577 (open pull request) adds parameter-insensitive, case-insensitive matching for
  `application/problem+json` on downloads and uploads. Its matcher explicitly rejects
  `application/json`, and its publish diff leaves `extract_error_message` unchanged.
- astral-sh/uv#23575 (open issue) reports the same `charset=utf-8` trigger for RFC 9457 Problem
  Details on wheel downloads. It concerns `title` and `detail` on a separate client path, not
  the `code` field from a failed upload.
- astral-sh/uv#7475 (merged pull request) introduced `uv publish` and the exact comparison in
  `extract_error_message`. It establishes the behavior's origin; it did not fix or track this
  parameter-handling bug.

## Supporting evidence

- `crates/uv-publish/src/lib.rs:415` only deserializes the body into a `code` field when the entire
  header equals `application/json`. It returns the unmodified body on a mismatch or decode failure.
  In the failed-upload path at `crates/uv-publish/src/lib.rs:1424`, the Problem Details check is a
  separate branch before this fallback.
- `crates/uv/tests/it/publish.rs:1535` checks that an unparameterized `application/json` response
  displays the server's `code`; the neighboring Problem Details test covers a different media type
  and payload.
- RFC 9110 §8.3.1 specifies case-insensitive media type and subtype tokens and permits parameters
  in the header grammar. RFC 8259 §11 notes that `application/json` does not define `charset` and
  that adding it has no effect on compliant recipients. The HTTP 400 is still reported; the bug
  affects how uv presents its body, not whether uv reports an upload failure.

## Search scope

Searched open and closed GitHub issues and open, closed, and merged pull requests with authenticated
`gh`. Literal searches included `charset=utf-8`, `Content-Type`, `application/json`,
`application/problem+json`, `400 Invalid distribution file`, and `Server says`. Symptom searches
included publish upload errors, raw JSON, and server error messages. Cause and fix searches covered
case-insensitive media type matching, `extract_error_message`, and Problem Details, supplemented by
recent pull request listings, cross-references, and tagged source and commit history when some PR
keyword searches were rate-limited. No earlier item was found that tracks PyPI-style JSON extraction
for parameterized upload responses.

Ruled out astral-sh/uv#23576 and astral-sh/uv#23578: the resumed-download path skips reading the
Problem Details body even when the header is an exact match. The merged astral-sh/uv#17787 added
the separate Problem Details display path, not parameter support for plain JSON.
astral-sh/uv-dev#3339 tests parameterized Problem Details only, and astral-sh/uv#17334 concerns the
pre-upload index check rather than rendering the upload response body.
