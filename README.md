# JSON error messages from `uv publish` are ignored when `Content-Type` includes parameters (e.g. `charset=utf-8`)

Issue: astral-sh/uv#23579

Classification: bug

## Summary

Before the fix, `uv publish` printed the `code` field for a PyPI-style error with
`Content-Type: application/json`, but printed raw JSON if the header added a `charset`
parameter or varied the casing. The command still reported the HTTP 400 failure;
only the formatting of the error body changed.

## Classification

This is a bug in the upload diagnostic, not an upload success or failure bug.
The original `extract_error_message` in `crates/uv-publish/src/lib.rs:415` compared
the entire header value to `application/json`, so the parameterized and mixed-case
values bypassed `code` extraction.
That comparison dates to the original publish implementation; there is no evidence of a
regression. The related Problem Details work targets a different payload and does not
track this path.

## Reproduction

**Reproducible.** Tested with uv 0.13.12 (`x86_64-unknown-linux-gnu`) from `PATH`,
Python 3.12.3 for the mock server, and Ubuntu 24.04.5 LTS x86_64. The report lists
uv 0.13.13, Python 3.12.3, and Ubuntu 24.04 x86_64. The parent regression tests
also reproduced the bug with a debug build of the unfixed uv 0.13.13 checkout.

Copy `test/links/ok-1.0.0-py3-none-any.whl` into a fresh temporary working directory.
Use a Python `http.server.HTTPServer` bound to `127.0.0.1` on an ephemeral port that
reads the POST body and replies with HTTP 400 and the following JSON:

```json
{"message": "Error", "code": "400 Invalid distribution file.", "title": "Bad Request"}
```

Run the same command twice from the temporary directory, changing only the server's
response `Content-Type`. Here `$work` is the absolute temporary directory, `$port`
is the server's port, and `$uv_path` is the absolute path resolved by `command -v uv`.
The isolated environment and empty login fields avoid using any real credentials.

```sh
env -i PATH=/bin:/usr/bin HOME="$work/home" XDG_CONFIG_HOME="$work/home/config" \
  XDG_DATA_HOME="$work/home/data" XDG_CACHE_HOME="$work/cache" TMPDIR="$work" \
  "$uv_path" --no-config --cache-dir "$work/cache" publish \
  --trusted-publishing never --keyring-provider disabled \
  --publish-url "http://127.0.0.1:$port/" -u '' -p '' ok-1.0.0-py3-none-any.whl
```

Each run sent exactly one POST, reported `400 Bad Request`, and exited with status 2.

| Response `Content-Type` | Observed after `Server says:` |
| --- | --- |
| `application/json` | `400 Invalid distribution file.` |
| `application/json; charset=utf-8` | `{"message": "Error", "code": "400 Invalid distribution file.", "title": "Bad Request"}` |

Expected: both headers display only `400 Invalid distribution file.` The integration
test `upload_error_pypi_json` in `crates/uv/tests/it/publish.rs:1535` and the lower-level
test of the same name in `crates/uv-publish/src/lib.rs:2494` mock a 400 with plain
`application/json` and assert that the diagnostic prints `code`. Neither exercises the
parameterized response. The neighboring `upload_error_problem_details` integration
test uses `application/problem+json` and asserts a message from `title` and `detail`.

## Fix

**Fixed in the checkout.** `extract_error_message` now drops media-type parameters,
trims surrounding whitespace, and matches `application/json` case-insensitively.
It still prints the raw body if the media type does not match or the body cannot be
decoded into a string `code`. The separate RFC 9457 Problem Details parser is unchanged.

Both parent tests in `crates/uv/tests/it/publish.rs` initially passed with snapshots
that showed raw JSON for `application/json; charset=utf-8` and `Application/JSON`.
Changing only the snapshots and their descriptions made both tests fail because uv
still printed raw JSON. With the fix, both snapshots pass with the extracted `code`
and still assert the HTTP 400 and exit status 2.

Focused validation used the debug test profile: both parent cases, the plain
`application/json` upload control, the `application/problem+json` upload control,
and the existing RFC 9457 download test passed.

```sh
cargo test --locked -p uv --no-default-features --features test-pypi --test it -- \
  publish::upload_error_ network::rfc9457_problem_details_license_violation
cargo +stable fmt --all -- --check
```

## Related

- astral-sh/uv-dev#3343 supplied the charset and mixed-case publish regression tests.
- astral-sh/uv#23577 adds parameter-insensitive, case-insensitive matching for
  `application/problem+json` on downloads and uploads. Its matcher explicitly rejects
  `application/json`, and its publish diff leaves `extract_error_message` unchanged.
- astral-sh/uv#23575 reports the same `charset=utf-8` trigger for RFC 9457 Problem
  Details on wheel downloads. It concerns `title` and `detail` on a separate client path, not
  the `code` field from a failed upload.
- astral-sh/uv#7475 (merged pull request) introduced `uv publish` and the exact comparison in
  `extract_error_message`. It establishes the behavior's origin; it did not fix or track this
  parameter-handling bug.
- astral-sh/uv#23576 and astral-sh/uv#23578 concern a resumed download that skips reading the
  Problem Details body even with an exact header match. astral-sh/uv#17787 introduced the separate
  Problem Details display path, and astral-sh/uv-dev#3339 tests parameterized Problem Details only.
- astral-sh/uv#17334 concerns the pre-upload index check, not rendering the upload response body.

Pull request: https://github.com/astral-sh/uv-dev/pull/3344
