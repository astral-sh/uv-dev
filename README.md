# RFC 9457 problem details are not shown when a resumed wheel download (Range request) fails

Issue: astral-sh/uv#23576

Classification: bug

## Summary

`uv pip install` displays the RFC 9457 `title` and `detail` when a wheel GET receives a 403, but omits them when a resumed GET receives the same status and `application/problem+json` body. The 403 itself is reported in both cases. The report expects the server's message in both diagnostics.

## Classification

This is a gap in an existing diagnostic, not a request for a new response format or for resumable downloads. The resume path used the status-only conversion when it landed, and the behavior was reproduced on a release older than the reported one. No existing item was found that tracks this specific omission.

## Reproduction

**Outcome: reproducible.** Tested the installed uv 0.13.12 (`x86_64-unknown-linux-gnu`) with CPython 3.12.3 on Ubuntu 24.04, Linux 7.0.0-1018-aws, x86_64. The report used uv 0.13.13 with Python 3.12.3 on Linux 6.8.0-1070-azure, x86_64; uv 0.13.13 was not run here.

A standalone Python HTTP server bound to `127.0.0.1` served a one-wheel Simple index for `demo==1.0` and its separate `.metadata` file. For each case, start a fresh server and run the following in a fresh temporary directory, with `PORT` set to the server's port:

```sh
UV_HTTP_RETRIES=1 uv --no-config pip install --no-cache --no-python-downloads \
  --python /usr/bin/python3 --target target --index-url "http://127.0.0.1:${PORT}/simple/" demo
```

- **Control:** The first wheel GET returned 403 with `Content-Type: application/problem+json` and body `{"status":403,"title":"Forbidden","detail":"This file is blocked by policy."}`. uv exited 2 and printed both `Server message: Forbidden, This file is blocked by policy.` and `HTTP status client error (403 Forbidden)`.
- **Interrupted transfer:** The first three full wheel GETs each returned 200 with the full wheel's `Content-Length` and `Accept-Ranges: bytes`, sent only the first half of the wheel, and closed the connection. The server then logged a wheel GET with `Range: bytes=50358-` and returned the identical 403 response. uv exited 2 and printed `Failed to download demo==1.0` with the 403 status, but no `Server message` line.

**Test coverage:** `rfc9457_problem_details_license_violation` in `crates/uv/tests/it/network.rs:735` snapshots the server message and status for a direct-URL wheel GET that immediately returns 403. `direct_url_range_resume` in `crates/uv/tests/it/network.rs:1516` asserts one resumed request and successful installation. The parent regression, `rfc9457_problem_details_range_resume` in `crates/uv/tests/it/network.rs:1522`, combines the two: it asserts three full wheel GETs, one resumed GET, and a terminal 403 with a Problem Details body.

## Fix

**Outcome: fixed.** The normal download path in `crates/uv-client/src/cached_client.rs:705` parses Problem Details on an HTTP error, but the resumed wheel path returned the raw `error_for_status_ref()` error before inspecting the body. The resume path in `crates/uv-distribution/src/distribution_database.rs:1384` now calls the same `ProblemDetails::try_from_response` parser and attaches its result to the existing wrapped status error. It still reports the underlying HTTP status, and the special 416 fallback remains unchanged. The fix does not change media-type matching or the separate wheel-metadata Range path.

The parent regression passed unchanged with a status-only snapshot. Updating it to require `Server message: Forbidden, This file is blocked by policy.` caused a snapshot failure solely for that missing line before the production change. With the fix, it passes with the message, the 403, and the same request counts and exit status.

Nine focused debug-profile integration tests passed: the updated regression, the immediate-403 Problem Details control, successful and partial resumes (including unknown range length), ignored Range handling, invalid Range retry handling, and both 416 fallback cases. The successful resume tests exercise downloading, verifying, and installing a wheel via `uv pip sync` from a `pylock.toml` fixture. Workspace formatting and `git diff --check` also passed.

## Related

- astral-sh/uv-dev#3340 — Added the parent regression fixture for a 403 returned on a resumed wheel GET.
- astral-sh/uv#23575 — Also loses the RFC 9457 message, but when the `Content-Type` includes parameters. The reproduced response uses plain `application/problem+json`.
- astral-sh/uv#23577 — Proposes a fix for astral-sh/uv#23575 by changing Problem Details media-type matching, not the wheel resume path.
- astral-sh/uv#21570 (merged PR) — Added HTTP Range retries for interrupted wheel downloads and introduced the status-only check on the resumed response. It implemented resumption, not Problem Details handling for resumed responses.
- astral-sh/uv#16199 (merged PR) — Introduced RFC 9457 error messages for ordinary download failures, including an integration test for a server-provided message. It predates the resume path and did not cover it.
- astral-sh/uv#16934 tracks adding resumption; astral-sh/uv#21614 updates timeout snapshots. Neither covers HTTP error bodies on resume.
- astral-sh/uv#20772 concerns authentication diagnostics; astral-sh/uv#21349 concerns Range requests for wheel metadata, not resuming a wheel transfer.

Pull request: https://github.com/astral-sh/uv-dev/pull/3342
