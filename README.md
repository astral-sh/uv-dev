# Marker with trailing space in wildcard version (python_version == "2.* ") is silently ignored, making the dependency unconditional

Issue: astral-sh/uv#23659

Classification: bug

## Summary

With `requests; python_version == "2.* "` in `requirements.in`, `uv pip compile --python-version 3.11 requirements.in` includes `requests` and its transitive dependencies without a marker diagnostic. The trailing space is inside the quotes. The marker should exclude the dependency on Python 3.11, as it does without the trailing space, rather than silently making it unconditional. astral-sh/uv#23660 proposes a fix and is open.

## Draft response

Thanks for the clear reproduction. I confirmed that uv 0.13.13 rejects the space after `.*` and drops the marker, so it includes `requests` when compiling for Python 3.11. astral-sh/uv#23660 proposes accepting trailing whitespace in wildcard versions. In the meantime, use `requests; python_version == "2.*"` to keep the dependency excluded on Python 3.11.

## Classification

This is a correctness bug: a space after `.*` changes a Python 2-only requirement into an unconditional one without a diagnostic. No earlier item tracks this exact parser failure. astral-sh/uv#23660 was opened in response to this issue, not before it. The same behavior reproduces on uv 0.13.12 and 0.13.13, and the nearby fixes address different mechanisms.

## Related

- astral-sh/uv#23660 (open PR), Allow trailing whitespace after wildcard version patterns. The direct response to this report changes `parse_wildcard` to consume trailing ASCII whitespace while still rejecting trailing non-whitespace. It adds version parser tests and is not a prior duplicate.
- astral-sh/uv#23454 (merged PR), Preserve environment markers when fixing invalid requirements. Shipped in 0.13.13; it prevents lenient dependency specifier repairs from rewriting marker text after `;`. Here the marker text reaches the PEP 440 parser unchanged and the whitespace causes that parser to reject it.
- astral-sh/uv#21310 (closed issue), uv-pep508 evaluates python_version in a,b,c as always true. The same kind of unconditional result came from dropping a comma-separated `python_version in` comparison. That discussion concerns version containment, not the supported `==` comparison or whitespace after a wildcard.

## Supporting evidence

- Reproduced with the published Linux uv 0.13.13 binary and CPython 3.11.18: the reported input resolves five packages without a marker diagnostic; both `"2.*"` and `"2.7 "` produce no package pins. The reported input also resolves five packages on uv 0.13.12. Independently, `packaging` 26.4 evaluates `python_version == "2.* "` to false for Python 3.11.
- `crates/uv-pep440/src/version.rs:1999` consumes trailing whitespace for non-wildcard versions, but `parse_wildcard` at `crates/uv-pep440/src/version.rs:2141` requires end of input immediately after `.*`. `parse_version_expr` at `crates/uv-pep508/src/marker/parse.rs:551` reports the parse failure to its reporter and returns no expression. The requirement defaults a missing marker to true at `crates/uv-pep508/src/lib.rs:1049` and `crates/uv-pep508/src/marker/tree.rs:775`. The released CLI did not surface a diagnostic in the reproduction, including with `-v`.

## Search scope

Searched open and closed issues and open, closed, and merged PRs for the literal wildcard/space and `python_version` terms, `uv pip compile --python-version`, and the parser error `wildcards in versions must be at the end`. Broadened to ignored or always-true markers and missing warnings, then checked PEP 440 wildcard parsing, specifier repair, and version history separately. Followed comments and linked fixes, including astral-sh/uv#21311 for comma-separated containment. Ruled out astral-sh/uv#6169 and its fix astral-sh/uv#6171 (prerelease marker evaluation) and astral-sh/uv#23406 and its fix astral-sh/uv#23447 (missing-dot repair of the package specifier).
