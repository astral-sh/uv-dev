# Marker with trailing space in wildcard version (python_version == "2.* ") is silently ignored, making the dependency unconditional

Issue: astral-sh/uv#23659

Classification: bug

## Summary

`uv pip compile` treats `requests; python_version == "2.* "` as unconditional when targeting Python 3.11. The trailing space is inside the quotes. Removing it makes the marker exclude `requests` as intended and is a workaround. astral-sh/uv#23660 proposes accepting the trailing whitespace.

## Classification

This is a correctness bug: a space after `.*` changes a Python 2-only requirement into an unconditional one without a diagnostic. The dependency should be excluded on Python 3.11 if the marker is accepted, or uv should report the parse failure if it is rejected. The behavior is present in both uv 0.13.12 and 0.13.13, so it was not introduced by 0.13.13. No earlier item was found tracking this exact parser failure; astral-sh/uv#23660 was opened in response to this report.

## Reproduction

**Outcome: reproducible.** Tested on Ubuntu 24.04.5 LTS (Linux x86-64), with CPython 3.11.18 and a Python 3.11 compile target. Used uv 0.13.12 from `PATH` and the published uv 0.13.13 Linux binary from PyPI. The fixture, interpreter, cache, and second uv version were all isolated in a temporary directory.

From the temporary directory, with `python311` set to the path of the CPython 3.11 interpreter:

```sh
printf '%s\n' 'requests; python_version == "2.* "' > requirements.in
uv --no-config pip compile --python "$python311" --python-version 3.11 --only-binary :all: requirements.in
```

Both versions exited successfully and emitted an unmarked `requests` pin plus four transitive pins (`certifi`, `charset-normalizer`, `idna`, and `urllib3`). Neither printed a warning or error; a `-v` run on 0.13.13 also showed no marker diagnostic. On 0.13.13, replacing the marker value with either `"2.*"` (no space) or `"2.7 "` (exact version with a space) emitted only the generated header, with no package pins. Independently, `packaging` 26.4 evaluated the original marker to false for Python 3.11 and true for Python 2.7.

The closest checked tests do not exercise this input: `test_marker_version_star` in `crates/uv-pep508/src/marker/tree.rs:3129` checks a matching wildcard without trailing whitespace, and `no_strip_markers` in `crates/uv/tests/pip_compile/pip_compile.rs:8805` compiles a matching `python_version > '3.11'` marker without a wildcard. No integration coverage for whitespace after a wildcard inside a quoted marker was found in the checkout.

## Related

- astral-sh/uv#23660 (open PR), Allow trailing whitespace after wildcard version patterns. The direct response to this report changes `parse_wildcard` to consume trailing ASCII whitespace while still rejecting trailing non-whitespace. It adds version parser tests and is not a prior duplicate.
- astral-sh/uv#23454 (merged PR), Preserve environment markers when fixing invalid requirements. Shipped in 0.13.13; it prevents lenient dependency specifier repairs from rewriting marker text after `;`. Here the marker text reaches the PEP 440 parser unchanged and the whitespace causes that parser to reject it.
- astral-sh/uv#21310 (closed issue), uv-pep508 evaluates python_version in a,b,c as always true. The same kind of unconditional result came from dropping a comma-separated `python_version in` comparison. That discussion concerns version containment, not the supported `==` comparison or whitespace after a wildcard.

## Implementation notes

In the checkout, the version parser consumes trailing whitespace for non-wildcard versions (`crates/uv-pep440/src/version.rs:1999`), but `parse_wildcard` requires end of input immediately after `.*` (`crates/uv-pep440/src/version.rs:2141`). This is consistent with the two controls. On a version parse failure, `parse_version_expr` calls its reporter and returns no expression (`crates/uv-pep508/src/marker/parse.rs:551`). A requirement with no remaining marker defaults to true (`crates/uv-pep508/src/lib.rs:1049`, `crates/uv-pep508/src/marker/tree.rs:775`).

## Search scope

Searched open and closed issues and open, closed, and merged PRs for the literal wildcard/space and `python_version` terms, `uv pip compile --python-version`, and the parser error `wildcards in versions must be at the end`. Broadened to ignored or always-true markers and missing warnings, then checked PEP 440 wildcard parsing, specifier repair, and version history separately. Followed comments and linked fixes, including astral-sh/uv#21311 for comma-separated containment. Ruled out astral-sh/uv#6169 and its fix astral-sh/uv#6171 (prerelease marker evaluation) and astral-sh/uv#23406 and its fix astral-sh/uv#23447 (missing-dot repair of the package specifier).
