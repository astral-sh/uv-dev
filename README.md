# Marker with trailing space in wildcard version (python_version == "2.* ") is silently ignored, making the dependency unconditional

Issue: astral-sh/uv#23659

Classification: bug

## Summary

In the affected releases, `uv pip compile` treats `requests; python_version == "2.* "` as unconditional when targeting Python 3.11. The trailing space is inside the quotes. The same parser drops Python constraints in `tool.uv.environments`, which can produce an unrestricted lockfile. Removing the space is a workaround on affected releases.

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

Both parent regression tests passed on the unpatched checkout while asserting the bug. The `pip compile` fixture resolved a local wheel for Python 3.11 despite its Python 2 marker. With `environments = ["python_version == '2.* '"]` and `requires-python = ">=3.11"`, `uv lock --offline` succeeded, wrote an empty `supported-markers` list, and `uv sync --frozen --offline` accepted the resulting lockfile.

The same cause affected a project whose `requires-python = ">=3.10"` overlaps `environments = ["python_version == '3.10.* '"]`. On Python 3.12, the unpatched build resolved and installed the dependency instead of rejecting the unsupported environment. The uv 0.13.12 comparison without the trailing space wrote the supported marker to `uv.lock` and rejected Python 3.12 during both regular and frozen sync.

## Fix

The shared PEP 440 parser now consumes trailing ASCII whitespace after `.*`, as it does for non-wildcard versions. It still rejects trailing non-whitespace. This keeps the marker intact for both requirements and environment selectors without changing how invalid markers are reported.

The updated parent `pip compile` test expects no pins, and the updated parent lock test expects a disjoint-environment error with no lockfile written. The existing sync environment test now uses a quoted wildcard with trailing whitespace and checks that both regular sync and frozen sync reject Python 3.12 using the generated lockfile. All three updated tests failed as expected before the production change and passed after it.

Focused debug-profile validation passed: `compile_requirements_in_wildcard_marker_trailing_space`, `no_strip_markers`, `lock_environment_wildcard_marker_trailing_space`, `lock_conflicting_environment`, `lock_simplified_environments`, and `sync_environment` (including the frozen lockfile read). `cargo +stable fmt --all -- --check` and `git diff --check` also passed.

## Related

- astral-sh/uv#23660 (open PR), Allow trailing whitespace after wildcard version patterns. The direct response to this report changes `parse_wildcard` to consume trailing ASCII whitespace while still rejecting trailing non-whitespace. It adds version parser tests and is not a prior duplicate.
- astral-sh/uv-dev#3398 adds the parent regression tests for `pip compile` and `lock`.
- astral-sh/uv#23454 (merged PR), Preserve environment markers when fixing invalid requirements. Shipped in 0.13.13; it prevents lenient dependency specifier repairs from rewriting marker text after `;`. Here the marker text reaches the PEP 440 parser unchanged and the whitespace causes that parser to reject it.
- astral-sh/uv#21310 (closed issue), uv-pep508 evaluates python_version in a,b,c as always true. The same kind of unconditional result came from dropping a comma-separated `python_version in` comparison. That discussion concerns version containment, not the supported `==` comparison or whitespace after a wildcard.

## Implementation notes

Before the fix, the non-wildcard path already consumed trailing whitespace (`crates/uv-pep440/src/version.rs:1999`), but `parse_wildcard` required end of input immediately after `.*`. On a version parse failure, `parse_version_expr` calls its reporter and returns no expression (`crates/uv-pep508/src/marker/parse.rs:551`). A requirement or environment selector with no remaining marker defaults to true. That made the dependency unconditional and let the environment restriction disappear from the serialized lockfile.

## Search scope

Searched open and closed issues and open, closed, and merged PRs for the literal wildcard/space and `python_version` terms, `uv pip compile --python-version`, and the parser error `wildcards in versions must be at the end`. Broadened to ignored or always-true markers and missing warnings, then checked PEP 440 wildcard parsing, specifier repair, and version history separately. Followed comments and linked fixes, including astral-sh/uv#21311 for comma-separated containment. Ruled out astral-sh/uv#6169 and its fix astral-sh/uv#6171 (prerelease marker evaluation) and astral-sh/uv#23406 and its fix astral-sh/uv#23447 (missing-dot repair of the package specifier).

Pull request: https://github.com/astral-sh/uv-dev/pull/3400
