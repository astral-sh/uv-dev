# RFC 9457 problem details are not shown when a resumed wheel download (Range request) fails

Issue: astral-sh/uv#23576

Classification: bug

## Summary

On uv 0.13.13, a `uv pip install` against the reporter's local index shows the RFC 9457 `title` and `detail` when the original wheel request returns a 403. If the server interrupts the transfer and returns the same `application/problem+json` body and 403 to a follow-up `Range` request, uv shows only the HTTP status. The expected diagnostic is `Server message: Forbidden, This file is blocked by policy.` in addition to the 403.

The original Problem Details and download-resume implementations explain the discrepancy. The open media-type issue and its PR concern a different way of losing the same diagnostic; neither covers the resumed response.

## Draft response

Your comparison shows a bug in the resume path. uv reads the Problem Details body when the initial download returns a 403, but when the same error comes back on a resumed `Range` request, uv returns the status without reading the body. The next step is to apply the same error-body handling to resumed downloads and add a test that checks for both the server message and the 403 status. The `Content-Type` parameter handling in astral-sh/uv#23575 is separate: your example uses plain `application/problem+json`.

## Classification

The source confirms a gap in an existing diagnostic, not a request for a new response format or for resumable downloads. The resume path used the status-only conversion when it landed, so this is not a recurrence of a previously fixed resume-path bug. No existing item was found that tracks this specific omission.

## Related

- astral-sh/uv#23575 (open issue) — Also loses the RFC 9457 message, but only when the `Content-Type` includes parameters. This report uses the exact media type and fails because the resume path does not invoke the parser at all.
- astral-sh/uv#23577 (open PR) — Implements the media-type fix for astral-sh/uv#23575. The diff changes Problem Details media-type matching, not the wheel resume path, so it would not fix this reproduction.
- astral-sh/uv#21570 (merged PR) — Added HTTP Range retries for interrupted wheel downloads and introduced the status-only check on the resumed response. It implemented resumption, not Problem Details handling for resumed responses.
- astral-sh/uv#16199 (merged PR) — Introduced RFC 9457 error messages for ordinary download failures, including an integration test for a server-provided message. It predates the resume path and did not cover it.

## Supporting evidence

`crates/uv-client/src/cached_client.rs:675` shows that a fresh request checks HTTP status, passes an error response to `ProblemDetails::try_from_response`, and attaches the parsed details to the status error. `crates/uv-client/src/error.rs:87` shows that the parser accepts the exact media type used here. The ordinary wheel-error test in `crates/uv/tests/it/network.rs:735` checks that the server message is printed.

By contrast, `crates/uv-distribution/src/distribution_database.rs:1371` sends the resumed request and propagates `error_for_status_ref()` without parsing the body. The conversion in `crates/uv-distribution/src/error.rs:260` has no Problem Details context. The special 416 branch deliberately returns the original error so the outer retry policy can restart in full; the proposed regression test should exercise a terminal 403 on a resumed request rather than that fallback.

The release notes place ordinary Problem Details support in 0.9.4 and download resumption in 0.12.14, both before the reported 0.13.13 release. The reproduction is from the report; the cause and feature history were checked against source and merged patches, not by running the reproducer.

## Search scope

Searched open and closed issues and open, closed, and merged PRs for `RFC 9457` and `RFC9457`, `application/problem+json`, `Server message`, the 403 download error, and resumed wheel downloads. Separately searched for HTTP error response bodies, interrupted or partial downloads, Range retries, and the source identifiers `error_for_status_ref` and `from_reqwest_with_problem_details`. Checked matching PR history and release notes and followed the references from the original Problem Details and resumption work.

The general error-body request in astral-sh/uv#20772 concerns authentication diagnostics, not an RFC 9457 response on resume. astral-sh/uv#21349 concerns Range requests for reading wheel metadata, not resuming a wheel transfer. astral-sh/uv#16934 tracks adding resumption, and the follow-up astral-sh/uv#21614 updates timeout snapshots, not the handling of HTTP error bodies.
