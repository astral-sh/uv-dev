# A non-standard HTTP status (618) is read as the wheel: no retry and a misleading zip error

Issue: astral-sh/uv#23500

Classification: bug

## Summary

The reporter saw intermittent `uv sync --locked` failures while fetching a wheel from GitHub Releases with uv 0.13.10 on GitHub-hosted Linux runners. Their local reproduction on macOS 15 arm64 used uv 0.13.12 and Python 3.12.12. Independent loopback tests reproduced the ZIP error and lack of retries with uv 0.13.9 on Linux, both for a direct-wheel install and for a locked project. Only the controlled tests establish which status uv received; the downstream CI logs show the ZIP error, not the HTTP status.

## Classification

This is a correctness bug: uv reads the body of an invalid HTTP response as wheel data and reports an archive failure rather than the response status. RFC 9110 §15 treats statuses outside `100`–`599` as invalid and recommends processing them like `5xx`. The reporter expects uv to reject unsuccessful final download responses before parsing the body, report the original status, and apply the server-error retry policy to invalid `600`–`999` statuses.

A maintainer recommends treating non-conforming HTTP responses as hard errors. For `618`, that points to rejecting the response before wheel parsing and reporting the status as an HTTP error. The comment favors failing rather than recovering, but does not explicitly specify whether to retry first; `5xx`-style retries are the reporter’s request, not an agreed requirement.

The observed contrast is consistent with the checkout: `crates/uv-client/src/retry.rs:49` delegates received responses to the HTTP retry classifier, `crates/uv-client/src/cached_client.rs:705` checks fresh responses with `error_for_status_ref()`, and `crates/uv-client/src/registry_client.rs:1473` streams the body into the wheel metadata reader. The separate `is_retryable_status_error()` helper applies to an already-constructed reqwest error, not directly to the received response.

## Reproduction

**Outcome: reproducible.** Tested the installed uv 0.13.9 (`x86_64-unknown-linux-gnu`) with CPython 3.12.3 on Linux x86_64. The reported uv 0.13.10 and 0.13.12 binaries and the GitHub CDN were not exercised. All files, cache paths, and the home directory were isolated in temporary storage; no ambient proxy or uv settings were used.

Use a loopback HTTP/1.1 server on `$PORT` that returns the status in the first path segment for both `HEAD` and `GET`. Set `Content-Type: application/octet-stream` and `Content-Length` to the byte length of `b'\n<?xml version="1.0"?><error>not a wheel</error>\n'`; send those bytes on `GET` only. Do not advertise byte ranges. Log each request method and response status. From a temporary directory, with `$PYTHON` pointing at the local interpreter:

```sh
uv pip install -q --no-config --no-cache --no-index --python "$PYTHON" --target out-618 \
  "example-pkg @ http://127.0.0.1:$PORT/618/example_pkg-1.0.0-py3-none-any.whl"
uv pip install -q --no-config --no-cache --no-index --python "$PYTHON" --target out-503 \
  "example-pkg @ http://127.0.0.1:$PORT/503/example_pkg-1.0.0-py3-none-any.whl"
```

- **618:** One `HEAD` and one `GET`, with no retries. The command exited 1 and reported `Failed to read metadata`, `Failed to read from zip file`, and `Encountered an unexpected header (actual: 0x783f3c0a, expected: 0x4034b50).` The actual header matches the first four bytes of the error body. The diagnostic did not identify 618 as an HTTP status.
- **503 control:** Four `HEAD` requests, no `GET`. The command exited 2 and reported `Request failed after 3 retries` and `HTTP status server error (503 Service Unavailable)`.
- **Locked sync:** In a temporary project with a single direct wheel dependency and no dependency groups, served a valid wheel with 200 for `uv lock --no-config --no-cache --no-index --python "$PYTHON"`. Then switched the same URL to 618 and the XML body and ran `uv sync --locked --no-config --no-cache --no-index --python "$PYTHON"`. It exited 2 after one `HEAD` and one `GET`, reporting `Failed to generate package metadata` followed by the same ZIP error and header, with no HTTP status diagnostic or retries.

Existing tests reviewed: `install_http_retries` in `crates/uv/tests/it/network.rs:618` checks six attempts and a 503 diagnostic for an index `GET` with five configured retries; it does not cover a direct wheel or status 618. `retried_status_codes` in `crates/uv-client/src/retry.rs:547` asserts parity between the HTTP middleware and uv's error retry classifier over registered codes in `100..599` plus 420; it does not exercise 618.

## Related

- wangzitian0/infra2#2166 (open issue): The downstream CI report shows the same command failure and exact ZIP header bytes. It does not establish the status received by the failing CI request and tracks downstream CI mitigations, not the uv fix.
- astral-sh/uv#15617 (merged PR): Added a parity test for HTTP response retries. The test loops over `100..599` and checks registered codes plus `420`; it never exercises `618` or any other `600`–`999` status.
- astral-sh/uv#13897 (merged PR): Added retry counts to cached-client HTTP status errors. Its status-reporting path still relies on `error_for_status_ref()`, which doesn’t produce an error for `618`.
- astral-sh/uv#13737 (closed issue): A follow-up wheel download received an error page with HTTP `200` and failed in ZIP parsing. The fix in astral-sh/uv#13743 propagates authentication to the file URL, rather than changing status validation or retries.
- astral-sh/uv#15056 (closed issue): A maintainer discussed retrying an unregistered `420` from a registry. That is within the HTTP `4xx` range; the linked fixes astral-sh/uv#15079 and astral-sh/uv#15111 addressed HTTP/2 behavior, not invalid statuses above `599`.
- astral-sh/uv#11636 (open issue): Reports intermittent wheel installs with the same `Failed to read from zip file` text. The discussion and diagnostic change in astral-sh/uv#15626 do not establish an HTTP response status or the same failure mechanism.

Prior issue and PR searches did not identify an existing report or fix for this status range. They ruled out astral-sh/uv#3687 (similar ZIP header error tied to private index authentication), astral-sh/uv#8031 (a ZIP64 parsing case fixed by astral-sh/uv#9110), astral-sh/uv#22672 (dropped `GET`/`HEAD` dispatch tasks, not a received response), and astral-sh/uv#23332 (a ZIP size check shipped in 0.13.10, not HTTP status validation).
