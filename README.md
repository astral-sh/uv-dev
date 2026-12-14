# uv mishandles invalid requirement with two `@` tokens, produces confusing "Distribution not found" instead of parsing error

Issue: astral-sh/uv#23776

Classification: bug

## Summary

On Windows 11 with uv 0.13.7 and Python 3.13.9, `uv pip install --dry-run "demo-pkg[full] @ file:///tmp/pkg @ invalid"` treats the trailing ` @ invalid` as part of the file path and reports `Distribution not found at:`. The reporter's pip comparison rejects the requirement at the URL boundary. The same uv error reproduces on Linux, including without the extra. The closest precedents cover URL/marker boundaries and a separate file-URL decoding bug; none tracks this malformed suffix.

## Draft response

I reproduced this on Linux with uv 0.13.7 as well. uv takes the trailing ` @ invalid` as part of the file path and reports a missing distribution. It should flag the unexpected text after the URL before attempting the lookup. To install the intended local package, remove ` @ invalid` and use the file URL for the actual package directory.

## Classification

This is a parsing and diagnostic bug: under the PEP 508 direct-reference grammar, whitespace after the URI can introduce a semicolon-delimited marker or end the requirement; it cannot introduce a second standalone `@` token. The reported input instead reaches local distribution lookup. The URL scanner has the relevant behavior in the 2024 marker fix, in 0.13.7, and in the checkout, so there is no evidence this is a regression of a prior fix. A fix should target trailing tokens at the URL boundary, not reject every `@` after the separator: `@` can be part of a URI, and uv also accepts local path inputs containing spaces.

## Related

- astral-sh/uv#8831 (closed issue): Another local requirement boundary bug, where `;` was consumed as part of a wheel path. That report concerned accepting a valid environment marker with the space after the delimiter, not rejecting unexpected trailing text after a named file URL.
- astral-sh/uv#8836 (merged pull request): Fixed astral-sh/uv#8831 in the URL scanner by allowing a semicolon adjacent to a URL when whitespace follows. Its scanner still consumes whitespace followed by a standalone `@`, so it did not fix this case.
- astral-sh/uv#1537 (closed issue): The same `Distribution not found at:` diagnostic from `uv pip install` with a named `file:` reference, but the original input was a valid URI with a percent-encoded path character that uv failed to decode.
- astral-sh/uv#1541 (merged pull request): Fixed astral-sh/uv#1537 by percent-decoding file URLs during path normalization. It did not change the requirement grammar or which text becomes part of the URL.

## Supporting evidence

- Reproduced offline in a disposable Linux virtual environment with the released uv 0.13.7 binary and CPython 3.12.3: `error: Distribution not found at: file:///tmp/pkg%20@%20invalid` (exit 1). Removing `[full]` produces the same result; the behavior is not specific to Windows or extras. uv 0.13.7 was published on November 3, 2026.
- The PyPA Dependency Specifiers specification defines `urlspec` as `@` followed by a URI reference and identifies whitespace as significant for detecting the URL boundary. In `crates/uv-pep508/src/lib.rs:736`, the named-requirement URL scanner consumes whitespace when it is followed by `@`, rather than leaving the suffix for the trailing-input check. The scanner in the 0.13.7 tag matches the checkout. The file-scheme branch in `crates/uv-pep508/src/verbatim_url.rs:504` converts the resulting text into a local path and file URL, yielding the observed `%20` for the spaces.
- A focused regression test should cover the quoted named file requirement with trailing ` @ invalid` and expect a parse error before distribution lookup. Check that valid URL path characters, encoded spaces, and environment markers remain supported.

## Search scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh`, using the exact diagnostics and encoded suffix, then direct URL, local path, whitespace, trailing-token, percent-encoding, and Windows normalization terms without the sample package or version. Checked follow-up fixes, recent PRs, and parser history against 0.13.7. Ruled out astral-sh/uv#5901 and astral-sh/uv#19320 (multiple `@` characters inside a Git URL), astral-sh/uv#23118 and astral-sh/uv#23124 (literal `#` in a bare archive path), and astral-sh/uv#20908 and astral-sh/uv#22032 (an existing metadata parse error hidden by the `--no-build` fallback). The exact pip diagnostic also matched astral-sh/uv#12639, but that issue was about splitting a quoted `-c` filename, fixed by astral-sh/uv#22290.
