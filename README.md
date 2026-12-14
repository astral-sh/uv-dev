# uv mishandles invalid requirement with two `@` tokens, produces confusing "Distribution not found" instead of parsing error

Issue: astral-sh/uv#23776

Classification: bug

## Summary

The reporter ran `uv pip install --dry-run "demo-pkg[full] @ file:///tmp/pkg @ invalid"` on Windows 11 x86 with uv 0.13.7 and Python 3.13.9. They expected a parse error after the direct URL, but uv reported `Distribution not found at:` with the suffix included in the file path. The same behavior reproduces with the installed uv 0.13.12 on Linux, without project configuration or network access.

## Classification

Parsing and diagnostic bug under the PEP 508 direct-reference grammar: after the URI and whitespace, the requirement ends or continues with a semicolon-delimited marker. The compatibility question is where to detect unexpected trailing tokens without rejecting valid `@` characters within a URI or breaking uv's support for local paths with spaces. No upgrade regression was reported. The observed diagnostic is consistent with the checkout's URL scanner accepting internal whitespace and the file URL handler normalizing the scanned text as a local path (`crates/uv-pep508/src/lib.rs:736` and `crates/uv-pep508/src/verbatim_url.rs:504`). To install the intended package, omit ` @ invalid` and use the URL of an existing package directory.

## Reproduction

**Reproducible.** Tested the `uv` executable on `PATH` (0.13.12) on Ubuntu 24.04.5 LTS x86_64 with CPython 3.12.3. The working directory, virtual environment, home, and cache were disposable; no package fixture, project, or index was needed. The uv commands were run with a clean environment and no configuration:

```sh
scratch=$(mktemp -d)
cd "$scratch"
mkdir home tmp
export HOME="$scratch/home" TMPDIR="$scratch/tmp" UV_CACHE_DIR="$scratch/cache"
uv --offline --no-config venv --python "$(command -v python3)" --no-python-downloads .venv
uv --offline --no-config pip install --dry-run --python .venv/bin/python \
  'demo-pkg[full] @ file:///tmp/pkg @ invalid'
```

uv exited 1 with `error: Distribution not found at: file:///tmp/pkg%20@%20invalid`, not a parse error. The spaces were encoded as `%20`; the second `@` remained literal. Removing `[full]` gave the same result. Removing the trailing ` @ invalid` instead gave the expected missing-distribution diagnostic for `file:///tmp/pkg`.

With pip 24.0 in a separate temporary environment, the same malformed argument passed to `pip install --no-index --dry-run` exited 1 with `Invalid requirement` and a path hint. That agrees with the report that pip rejects the input as a requirement, though it does not match the reporter's exact `Expected end or semicolon (after URL and whitespace)` wording. The reporter did not specify a pip version. Prior triage also recorded the same uv diagnostic on Linux with 0.13.7; this run did not retest that binary or Windows.

Nearby integration coverage is distinct: `install_editable_pep_508_cli` (`crates/uv/tests/pip_install/pip_install.rs:2693`) installs a valid named local file URL with an extra, while `missing_editable_directory` (`crates/uv/tests/pip_compile/pip_compile.rs:6939`) verifies the lookup diagnostic for a syntactically valid editable path that does not exist. Neither checks a standalone `@` after the URL.

## Related

- astral-sh/uv#8831 (closed issue): Another local requirement boundary bug, where `;` was consumed as part of a wheel path. That report concerned accepting a valid environment marker with the space after the delimiter, not rejecting unexpected trailing text after a named file URL.
- astral-sh/uv#8836 (merged pull request): Fixed astral-sh/uv#8831 in the URL scanner by allowing a semicolon adjacent to a URL when whitespace follows. Its scanner still consumes whitespace followed by a standalone `@`, so it did not fix this case.
- astral-sh/uv#1537 (closed issue): The same `Distribution not found at:` diagnostic from `uv pip install` with a named `file:` reference, but the original input was a valid URI with a percent-encoded path character that uv failed to decode.
- astral-sh/uv#1541 (merged pull request): Fixed astral-sh/uv#1537 by percent-decoding file URLs during path normalization. It did not change the requirement grammar or which text becomes part of the URL.

## Prior Related-Issue Search

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh`, using the exact diagnostics and encoded suffix, then direct URL, local path, whitespace, trailing-token, percent-encoding, and Windows normalization terms without the sample package or version. Checked follow-up fixes, recent PRs, and parser history against 0.13.7. Ruled out astral-sh/uv#5901 and astral-sh/uv#19320 (multiple `@` characters inside a Git URL), astral-sh/uv#23118 and astral-sh/uv#23124 (literal `#` in a bare archive path), and astral-sh/uv#20908 and astral-sh/uv#22032 (an existing metadata parse error hidden by the `--no-build` fallback). The exact pip diagnostic also matched astral-sh/uv#12639, but that issue was about splitting a quoted `-c` filename, fixed by astral-sh/uv#22290.
