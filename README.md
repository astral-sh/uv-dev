# A non-standard HTTP status (618) is read as the wheel: no retry and a misleading zip error

Issue: astral-sh/uv#23500

Classification: bug

## Summary

The reporter observed intermittent `uv sync --locked` failures while fetching a wheel from GitHub Releases with uv 0.13.10. On uv 0.13.12, a local direct-wheel `uv pip install` reproduction returns `618` with an XML error page: uv makes one `HEAD` request and one `GET` request, then reports `Failed to read from zip file` and an unexpected header (`0x783f3c0a`, the first bytes of the response body). With `503` instead, uv retries the `HEAD` request three times and reports the HTTP status. The report asks uv to reject unsuccessful final download responses before parsing the body and to handle invalid `600`–`999` statuses like transient server errors.

Prior work covers retries and diagnostics for recognized status errors and similar ZIP symptoms. None of it tracks this invalid-status path in uv.

## Draft response

Your local `618` versus `503` comparison isolates a bug in uv’s download path. The HTTP client returns `618` without flagging it as a status error, and the retry policy doesn’t treat it as transient. That lets the error page reach the wheel reader, which explains the ZIP diagnostic. The next step is to add a regression test and handle invalid `600`–`999` download responses like server errors, reporting the original status if retries are exhausted.

## Classification

This is a correctness bug: uv attempts to parse a failed HTTP response as a wheel, omits the status from the diagnostic, and misses the retry. The checkout confirms that path independent of the incident. Prior fixes address recognized HTTP status errors, transport failures, or invalid archive contents; there is no evidence that uv previously fixed this status range or that another uv issue already tracks it.

## Related

- wangzitian0/infra2#2166 (open issue): The downstream CI report shows the same command failure and exact ZIP header bytes. It does not establish the status received by the failing CI request and tracks downstream CI mitigations, not the uv fix.
- astral-sh/uv#15617 (merged PR): Added a parity test for HTTP response retries. The test loops over `100..599` and checks registered codes plus `420`; it never exercises `618` or any other `600`–`999` status.
- astral-sh/uv#13897 (merged PR): Added retry counts to cached-client HTTP status errors. Its status-reporting path still relies on `error_for_status_ref()`, which doesn’t produce an error for `618`.
- astral-sh/uv#13737 (closed issue): A follow-up wheel download received an error page with HTTP `200` and failed in ZIP parsing. The fix in astral-sh/uv#13743 propagates authentication to the file URL, rather than changing status validation or retries.
- astral-sh/uv#15056 (closed issue): A maintainer discussed retrying an unregistered `420` from a registry. That is within the HTTP `4xx` range; the linked fixes astral-sh/uv#15079 and astral-sh/uv#15111 addressed HTTP/2 behavior, not invalid statuses above `599`.
- astral-sh/uv#11636 (open issue): Reports intermittent wheel installs with the same `Failed to read from zip file` text. The discussion and diagnostic change in astral-sh/uv#15626 do not establish an HTTP response status or the same failure mechanism.

## Supporting evidence

- `crates/uv-client/src/retry.rs:46` delegates received HTTP responses to the `astral-reqwest-retry` classifier. It retries `5xx`, `408`, and `429`, not `618`. Its non-retryable classification passes the response through; it does not turn the status into an error. `is_retryable_status_error()` handles the separate case of an already-constructed reqwest error.
- `crates/uv-client/src/cached_client.rs:705` checks fresh responses with reqwest’s `error_for_status_ref()`. The pinned reqwest version only raises a status error for `4xx` and `5xx`, and the pinned `http` crate accepts codes through `999`. The streaming metadata callback at `crates/uv-client/src/registry_client.rs:1473` reads the resulting body as ZIP. The wheel extraction path also uses the cached client (`crates/uv-distribution/src/distribution_database.rs:1102`).
- RFC 9110, section 15, treats values outside `100`–`599` as invalid and recommends processing an invalid code like `5xx`. Preserve the numeric status in the diagnostic. A regression test should exercise the retry and final `618` error before ZIP parsing, without breaking redirect, partial-content, or cache revalidation handling.
- `CHANGELOG.md:6` and `CHANGELOG.md:43` date uv 0.13.12 to December 1, 2026, and uv 0.13.10 to November 24, 2026. GitHub’s December 1 notice at 18:47 UTC confirms intermittent `618` responses for release assets. The linked downstream failures were logged earlier that day at 03:12–04:26 UTC, and their logs show the body bytes, not the response status. The controlled local reproduction is the evidence for `618` handling.

## Search scope

Searched open and closed uv issues and open, closed, and merged PRs through authenticated GitHub CLI queries. Literal searches covered `618`, `0x783f3c0a`, both ZIP error fragments, `error_for_status`, and `is_retryable_status_error`. Conceptual searches covered invalid or unsuccessful statuses, error pages read as wheels, release asset fetch failures, and HTTP retries, including `area:network` results. The PR index omitted known matches, so the search also scanned repository PR titles across all states, checked open PR descriptions, and followed candidate comments and cross-references for fixes predating the reported releases.

Ruled out astral-sh/uv#3687 (similar ZIP header error tied to private index authentication), astral-sh/uv#8031 (same diagnostic wording, but a ZIP64 parsing case fixed by astral-sh/uv#9110), astral-sh/uv#22672 (dropped `GET`/`HEAD` dispatch tasks, not a received response), and astral-sh/uv#23332 (a ZIP size check shipped in 0.13.10, not HTTP validation).
