# RFC 9457 problem details are ignored when `Content-Type` includes parameters (e.g. `charset=utf-8`)

Issue: astral-sh/uv#23575

Classification: bug

## Summary

Confirmed on the reported uv 0.13.13 and the installed uv 0.13.12. For an otherwise identical wheel-download 403, uv prints the Problem Details `title` and `detail` when the header is exactly `application/problem+json` but omits them when the header includes `charset=utf-8` or uses mixed case. The install fails with 403 in all three cases; only the diagnostic changes.

## Reproduction

**Outcome: reproducible.** Tested on Ubuntu 24.04.5 LTS x86_64 with CPython 3.12.3. The first runs used uv 0.13.12 from `PATH`; the comparison runs used uv 0.13.13, 0.9.28, and 0.9.29 extracted from their official PyPI wheels in the temporary directory. No project, credentials, or external package index are needed. The working directory, cache, and install target were isolated from user state.

1. Start a loopback HTTP server on `127.0.0.1:$port`. Serve `/simple/demo/` as `200 text/html` with one link to `/files/demo-1.0-py3-none-any.whl`. Make that wheel endpoint return `403` to `HEAD` and `GET`, with `Content-Length` set and the following JSON body on `GET`:

   ```json
   {"status":403,"title":"Forbidden","detail":"This file is blocked by policy."}
   ```

2. From an empty temporary working directory, run this command once for each of the three wheel-response header values below, keeping the status and body the same:

   ```sh
   uv --no-config pip install --no-cache --python /usr/bin/python3 \
     --target target --index-url "http://127.0.0.1:$port/simple/" demo
   ```

Every invocation fetched the index, sent `HEAD` and `GET` for the wheel, exited with status 2, and printed `Failed to fetch` and `HTTP status client error (403 Forbidden)`. “Shown” below means the diagnostic also printed `Server message: Forbidden, This file is blocked by policy.`

| Wheel response `Content-Type` | uv 0.9.28 | uv 0.9.29 | uv 0.13.12 | uv 0.13.13 |
| --- | --- | --- | --- | --- |
| `application/problem+json` | Shown | Shown | Shown | Shown |
| `application/problem+json; charset=utf-8` | Shown | Omitted | Omitted | Omitted |
| `Application/Problem+JSON` | Omitted | Omitted | Omitted | Omitted |

Existing coverage: `rfc9457_problem_details_license_violation` in `crates/uv/tests/it/network.rs:735` mocks a `200` HEAD and `403` GET for a direct wheel URL and asserts both the server message and the 403 diagnostic. It only serves the bare lowercase media type. Neither reported variant is covered by that test. Cache revalidation and publishing were not exercised in these runs.

## Classification

This is a bug in existing RFC 9457 support, not a request to display arbitrary response bodies. RFC 9110 §8.3.1 defines the media type and subtype as case-insensitive and permits semicolon-delimited parameters. The IANA registration for `application/problem+json` defines no parameters and says to ignore unrecognized ones. uv should display the same Problem Details for all three headers tested here without changing the 403 failure.

The `charset` case is a confirmed fresh-download regression between uv 0.9.28 and 0.9.29. The mixed-case omission also occurs on uv 0.9.28, so it is not the same regression. The diff for astral-sh/uv#17787 replaces the fresh-download path’s case-sensitive prefix check with the shared full-string equality check, which still appears in `crates/uv-client/src/error.rs:87` and returns before reading the body on a mismatch. The cache-revalidation path already used exact equality before that change. For servers under the maintainer’s control, sending the bare lowercase type works around the missing details, not the 403 itself.

## Related

- astral-sh/uv#17787 (merged) — Added structured Problem Details rendering to `uv publish` and refactored download handling. It replaced the fresh-request prefix match with exact equality in the shared response helper, introducing the parameter regression. It did not fix media-type matching.
- astral-sh/uv#16199 (merged) — Introduced RFC 9457 download diagnostics and a 403 integration test for the bare media type. Its fresh-request path accepted the parameter example via a prefix check; its cache-revalidation path already used full-string equality. The review raised a real concern with prefix matching: it can also accept a different subtype such as `application/problem+json+abc`.
- astral-sh/uv#20772 (open) — Also reports a bare 401/403 diagnostic from a private package repository, but asks for details from a response body whose format is unspecified. The maintainer points to RFC 9457 as the structured alternative. It does not track rejection of parameterized or mixed-case Problem Details.

## Implementation Notes

Match the parsed type and subtype case-insensitively instead of restoring the raw prefix check, which would also accept a different subtype such as `application/problem+json+abc`. Add regression coverage for the parameterized and mixed-case download responses. The publish path has its own exact comparison in `crates/uv-publish/src/lib.rs:1425`; review it separately if sharing the matcher.

## Search scope

Initial triage found no issue or pull request already tracking media-type parameter or case matching after searching RFC 9457 and RFC 7807, registry error diagnostics, and media-type matching. It ruled out astral-sh/uv#16662 (Artifactory’s proprietary `errors[].message` body) and astral-sh/uv#15979 (superseded proposal for an `X-Error-Message` header).
