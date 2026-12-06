# RFC 9457 problem details are ignored when `Content-Type` includes parameters (e.g. `charset=utf-8`)

Issue: astral-sh/uv#23575

Classification: bug

## Summary

On uv 0.13.13, the reporter’s `uv pip install --no-cache --target … --index-url …` reproduction serves a 403 for a wheel download. With `Content-Type: application/problem+json`, uv displays `Server message:` with the body’s `title` and `detail`; with `application/problem+json; charset=utf-8`, the same body is skipped and only the HTTP status error remains. The report also identifies `Application/Problem+JSON` as a failing variant. The exact header comparison in the release source confirms both cases.

## Draft response

Thanks for the clear reproduction. uv 0.13.13 compares the entire `Content-Type` value before reading the response body, so both the `charset` parameter and mixed-case spelling cause uv to omit the server’s message. The parameter case regressed for fresh downloads in astral-sh/uv#17787. The fix is to match the parsed media type case-insensitively, ignoring unrecognized parameters, and add download tests for both forms. If you control the server, sending plain `application/problem+json` is a workaround for getting the detail shown; it won’t change the 403 itself.

## Classification

This is a bug in existing RFC 9457 support, not a request to display arbitrary response bodies. The parameter case is a confirmed fresh-download regression: uv 0.9.28 used a prefix match on that path; uv 0.9.29 shipped the shared exact match from astral-sh/uv#17787. The mixed-case variant was already rejected by the old case-sensitive matcher, as were parameters on the cache-revalidation path. No existing issue or pull request was found that tracks these media-type matching failures.

## Related

- astral-sh/uv#17787 (merged) — Added structured Problem Details rendering to `uv publish` and refactored download handling. It replaced the fresh-request prefix match with exact equality in the shared response helper, introducing the parameter regression. It did not fix media-type matching.
- astral-sh/uv#16199 (merged) — Introduced RFC 9457 download diagnostics and a 403 integration test for the bare media type. Its fresh-request path accepted the parameter example via a prefix check; its cache-revalidation path already used full-string equality. The review raised a real concern with prefix matching: it can also accept a different subtype such as `application/problem+json+abc`.
- astral-sh/uv#20772 (open) — Also reports a bare 401/403 diagnostic from a private package repository, but asks for details from a response body whose format is unspecified. The maintainer points to RFC 9457 as the structured alternative. It does not track rejection of parameterized or mixed-case Problem Details.

## Supporting evidence

- The `0.13.13` tag (published December 4, 2026) and checkout commit `03d0f8f` both use `ct == Self::CONTENT_TYPE` in `crates/uv-client/src/error.rs:87`. A mismatch returns `None` before any body read. Both the fresh-request and cache-revalidation HTTP error handlers call the helper in `crates/uv-client/src/cached_client.rs:634` and `crates/uv-client/src/cached_client.rs:705`.
- The download test `rfc9457_problem_details_license_violation` in `crates/uv/tests/it/network.rs:735` verifies the `Server message:` output for the plain type, not the two reported variants. Test the parameterized and mixed-case headers on a 403 download while continuing to reject unrelated media types. The publish path has a separate exact comparison in `crates/uv-publish/src/lib.rs:1425`; check it if extracting a shared matcher.
- RFC 9110 §8.3.1 makes the type and subtype case-insensitive and allows semicolon-delimited parameters. The IANA registration for `application/problem+json` defines no parameters and says to ignore unrecognized ones, including `charset`. This calls for matching the parsed type and subtype, not restoring a raw prefix check.
- Findings are from the tagged source, merged diffs, and existing tests. The reporter’s reproduction was not rerun.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests in `astral-sh/uv` using authenticated GitHub CLI. Literal searches covered RFC 9457, RFC 7807, `application/problem+json`, `charset`, `Server message:`, and the `Failed to fetch` / `403 Forbidden` diagnostic. Separate conceptual searches covered missing registry error bodies, `area:error-messages`, `area:registry`, and media-type parameters, case, and exact matching. Checked merged changes and release tags for the client’s parser and searched for pull requests referencing this report. Reviewed candidate discussions and followed the original implementation and publish refactor. Ruled out astral-sh/uv#16662 (Artifactory’s proprietary `errors[].message` body) and astral-sh/uv#15979 (superseded proposal for an `X-Error-Message` header).
