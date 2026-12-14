# uv mishandles invalid requirement with two `@` tokens, produces confusing "Distribution not found" instead of parsing error

Issue: astral-sh/uv#23776

Classification: bug

## Summary

The reporter ran `uv pip install --dry-run "demo-pkg[full] @ file:///tmp/pkg @ invalid"` on Windows 11 x86 with uv 0.13.7 and Python 3.13.9. They expected a parse error after the direct URL, but uv reported `Distribution not found at:` with the suffix included in the file path. The same behavior reproduces with the installed uv 0.13.12 on Linux, without project configuration or network access.

## Classification

Parsing and diagnostic bug under the PEP 508 direct-reference grammar: after the URI and whitespace, the requirement ends or continues with a semicolon-delimited marker. The named-requirement URL scanner consumed the whitespace and the standalone `@` before the trailing-input check. The file URL parser then normalized the whole string as a local path, so `uv pip install` searched for that path and `uv add --frozen` could record it without resolving it first. No upgrade regression was reported. To install the intended package, omit ` @ invalid` and use the URL of an existing package directory; percent-encode spaces if the suffix is meant to be part of the filename.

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

## Fix

The named-requirement URL scanner now ends an explicit `file:` URL before a standalone `@` token preceded by whitespace. The existing trailing-input check reports ``Expected end of input or `;`, found `@` `` rather than passing the suffix to file-path normalization. An `@` inside the URL, percent-encoded spaces, and literal ` @ ` in bare paths remain supported.

Both parent regressions from astral-sh/uv-dev#3443 passed with the original lookup error and malformed source write, then failed as expected when changed to require a parse error. Both pass with the fix. The project test now also checks that the rejected frozen add leaves `pyproject.toml` unchanged and that an encoded file URL with an extra and an environment marker writes a valid source which `uv lock` can read and resolve.

Focused debug validation passed for both `file_url_with_trailing_at` tests and `pip_compile::missing_path_requirement`. A disposable offline check also confirmed that `uv add --frozen` still records a bare path containing ` @ ` and `uv lock` resolves that source. Workspace formatting and `git diff --check` passed.

A malformed URL handwritten in `[project].dependencies` also no longer reaches lookup of the malformed file path. The static metadata reader can fall back to asking the build backend for metadata after a requirement parse error; that separate fallback can still mask the parse diagnostic and is unchanged.

## Related

- astral-sh/uv-dev#3443 (parent regression pull request): Captured the original `pip install` diagnostic and the `add --frozen` source write followed by a failing `lock`.
- astral-sh/uv#8831 (closed issue): Another local requirement boundary bug, where `;` was consumed as part of a wheel path. That report concerned accepting a valid environment marker with the space after the delimiter, not rejecting unexpected trailing text after a named file URL.
- astral-sh/uv#8836 (merged pull request): Fixed astral-sh/uv#8831 in the URL scanner by allowing a semicolon adjacent to a URL when whitespace follows. Its scanner still consumes whitespace followed by a standalone `@`, so it did not fix this case.
- astral-sh/uv#1537 (closed issue): The same `Distribution not found at:` diagnostic from `uv pip install` with a named `file:` reference, but the original input was a valid URI with a percent-encoded path character that uv failed to decode.
- astral-sh/uv#1541 (merged pull request): Fixed astral-sh/uv#1537 by percent-decoding file URLs during path normalization. It did not change the requirement grammar or which text becomes part of the URL.

## Prior Related-Issue Search

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh`, using the exact diagnostics and encoded suffix, then direct URL, local path, whitespace, trailing-token, percent-encoding, and Windows normalization terms without the sample package or version. Checked follow-up fixes, recent PRs, and parser history against 0.13.7. Ruled out astral-sh/uv#5901 and astral-sh/uv#19320 (multiple `@` characters inside a Git URL), astral-sh/uv#23118 and astral-sh/uv#23124 (literal `#` in a bare archive path), and astral-sh/uv#20908 and astral-sh/uv#22032 (an existing metadata parse error hidden by the `--no-build` fallback). The exact pip diagnostic also matched astral-sh/uv#12639, but that issue was about splitting a quoted `-c` filename, fixed by astral-sh/uv#22290.

Pull request: https://github.com/astral-sh/uv-dev/pull/3444
