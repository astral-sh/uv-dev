# silently accept malformed `python_version in 'a, b'` marker and evaluate it as always true

Issue: astral-sh/uv#23731

Classification: duplicate

## Summary

On Python 3.13.9, the reporter says `uv pip install --dry-run "six; python_version in '3.7, 3.8'"`
plans to install `six` without a diagnostic, while pip skips it. The report covers uv 0.13.7 and
0.13.13 on Windows and Linux. It asks uv either to honor the filter or to report that it was
ignored. The same comma-separated marker already evaluates to true in the parser reproduction in
astral-sh/uv#21310; the new report shows how that behavior surfaces in the CLI.

## Draft response

The dry run is consistent with how uv parses this marker: the comma causes the version comparison
to be dropped, leaving the requirement unconditional. This is the same case discussed in
astral-sh/uv#21310, which was closed as not planned. The current dependency spec does not allow
`in` on version fields. For metadata you control, use
`six; python_version == '3.7' or python_version == '3.8'` instead. If your main concern is the missing
CLI warning, please add this dry-run example to astral-sh/uv#21310 so it stays with the original
discussion.

## Classification

astral-sh/uv#21310 reports the same operand order, comma-separated versions (with and without
spaces), and result: the predicate is dropped and the requirement evaluates as unconditional. The
CLI reproduction and request for a visible diagnostic add useful context, but do not identify a
different trigger or a regression. The comma-support proposal is open and has not shipped; the
historical merged implementation supports whitespace-separated operands only.

## Related

- astral-sh/uv#21310 (closed as not planned) — Canonical report. It demonstrates that comma-separated
  right-hand version strings make `python_version in ...` evaluate to true for nonmatching
  interpreters, with or without spaces after the commas.
- astral-sh/uv#21311 (open, unmerged) — Proposed a comma separator for that exact case. A maintainer
  advised against extending support because version containment is invalid under the current
  dependency specification.
- astral-sh/uv#23659 (closed as not planned) — Another report of a dropped Python version guard with
  no visible diagnostic, but it uses `uv pip compile` and a trailing space in a wildcard `==`
  pattern, not a comma-separated `in` expression.
- astral-sh/uv#6172 (merged) — Introduced version-aware matching for whitespace-separated `in`
  operands so markers could be combined algebraically. Its review explicitly discussed commas, but
  the merged implementation did not support them.

## Supporting Evidence

- `crates/uv-pep508/src/marker/parse.rs:502` splits the quoted operand on whitespace. The first
  token, `3.7,`, is not a PEP 440 version. The membership parser reports a `Pep440Error` and returns
  no expression; the fallback comparison parser likewise cannot parse the comma-containing value.
  `crates/uv-pep508/src/lib.rs:1049` uses the default marker for a missing expression, and that
  default is `MarkerTree::TRUE` in `crates/uv-pep508/src/marker/tree.rs:775`.
- `crates/uv-pep508/src/marker/tree.rs:3388` explicitly tests that comma-separated markers evaluate
  to true both with and without spaces. The parser path is present in the 0.13.7, 0.13.13, and
  0.13.15 release sources. This is source and test coverage, not a new CLI run.
- `crates/uv-pep508/src/lib.rs:372` routes parser warnings through a tracing reporter, rather than
  returning a user-facing parse error. The CLI defaults tracing to off at normal verbosity in
  `crates/uv/src/lib.rs:196`. That explains why a parser diagnostic need not appear in the dry run.
- The Python Packaging User Guide's Dependency Specifiers specification says `in` and `not in`
  are invalid for version fields. It permits locking and installation tools to treat those
  comparisons as false; it does not require pip-style substring matching.

## Search Scope

Searched open and closed issues and open, closed-unmerged, and merged pull requests. Looked for the
literal `python_version in` expressions, comma-separated operands, and `Expected PEP 440 versions`;
searched separately for ignored markers, unconditional dependencies, unexpected `uv pip install`
selection, missing warnings, and parser fixes. Followed maintainer comments and cross-references.
Ruled out astral-sh/uv#21309 and astral-sh/uv#21312 as matches because they concern reversed
operands, and astral-sh/uv#4668 because it concerns universal resolution of valid comparisons.
astral-sh/uv#9338 moved marker diagnostics to parse time but did not fix containment or change
normal CLI warning visibility.
