# Reversed `~=` marker (version on the left) is evaluated with the operands swapped

Issue: astral-sh/uv#23603

Classification: bug

## Summary

On uv 0.13.5 and CPython 3.12.15, the reporter observes that `uv pip install --dry-run` selects or skips `six` incorrectly when a compatible-release (`~=`) marker puts the version literal to the left of `python_full_version` or `python_version`. uv treats the literal as the specifier version instead of the candidate. The closest precedent is a fix for reversed `~=` on **string** markers; no existing item was found that tracks the version-marker evaluation bug.

## Draft response

Thanks for the examples. uv currently treats `'3.9' ~= python_full_version` as `python_full_version ~= '3.9'`, but `~=` is directional: pip uses the Python version on the right to build the specifier and tests `3.9` against it. That explains why uv selects `six` in one example and skips it in the other when pip does the opposite. For version markers, please target pip-compatible evaluation rather than warning and ignoring the condition. A focused test for each outcome you showed with `python_full_version` (one match and one non-match) would cover the bug.

## Classification

This is a correctness bug, not a request for new syntax. uv accepts the expressions but changes their meaning, which can both include an inapplicable dependency and omit an applicable one. The warning-and-ignore behavior for strings does not make a valid version comparison optional. The version-marker behavior is present in the 0.13.5 tag and the checkout, and a 2024 test already encoded the same normalization. The later string fix did not change that branch, so there is no evidence of a regression from that fix or of a duplicate.

## Related

- astral-sh/uv#19782 (merged) — Fixed a panic for reversed `~=` on a string marker such as `"3" ~= sys_platform` by warning and ignoring it. Shipped in uv 0.11.21 on June 11, 2026. The diff leaves the adjacent version-marker branch unchanged, so it neither fixes nor tracks the wrong Boolean result for version markers.
- astral-sh/uv#5898 (merged) — The August 9, 2024 marker-tree rewrite added a negation test that gives `'3.6' ~= python_version` and `python_version ~= '3.6'` the same meaning. This is evidence of the longstanding behavior and identifies a test expectation to revisit; the PR addressed marker representation and simplification, not compatibility for reversed `~=`.
- astral-sh/uv#2247 (closed) — Also reported a pip discrepancy for a Python version marker with the literal on the left. In that case uv 0.1.15 rejected an unspaced ordered comparison at parse time; this report uses spaced syntax that parses and evaluates incorrectly.
- astral-sh/uv#2273 (merged) — Closed astral-sh/uv#2247 on March 7, 2024 by fixing tokenization when an operator immediately precedes a variable. It did not change how a parsed `~=` expression is evaluated.

## Supporting evidence

`crates/uv-pep508/src/marker/parse.rs:344` dispatches a quoted left operand and version-valued right operand to `parse_inverted_version_expr`. That function calls `invert()` at `crates/uv-pep508/src/marker/parse.rs:609` and builds a version specifier from the left literal at `crates/uv-pep508/src/marker/parse.rs:639`. `MarkerOperator::invert()` maps `TildeEqual` to itself at `crates/uv-pep508/src/marker/tree.rs:309`, incorrectly treating compatibility as symmetric. The existing negation test at `crates/uv-pep508/src/marker/tree.rs:3782` explicitly expects the two orders to agree. The separate warning for reversed string comparisons is at `crates/uv-pep508/src/marker/parse.rs:347`.

The Python packaging dependency spec defines version-valued marker comparisons in terms of the version specifier rules. A compatible-release specifier matches a candidate against its specified version; those two roles cannot be swapped. `packaging` and pip's vendored copy were checked with `python_full_version=3.12.15` and `python_version=3.12`. Both returned the following results. The uv column is from the report and agrees with the tagged and checkout source; the uv CLI was not rerun.

| Marker | pip / `packaging` | Reported uv 0.13.5 |
| --- | --- | --- |
| `'3.9' ~= python_full_version` | False | True |
| `'3.12.99' ~= python_full_version` | True | False |
| `'3.9' ~= python_version` | False | True |

## Search scope

Authenticated GitHub CLI searches covered open and closed issues and open, closed, and merged pull requests. Literal searches used `~=`, both Python marker keys, “operands swapped,” “version on the left,” `uv pip install` / `dry-run`, `0.13.5`, `parse_inverted_version_expr`, and `MarkerOperator::invert`. Conceptual searches removed `six` and the Python point release and looked for compatible-release marker comparisons, reversed and inverted operands, left- and right-hand marker variables, and string-marker warnings and fallbacks. Fix-oriented checks followed issue timelines, PR discussions and patches, source blame, and the 0.11.21 release notes and 0.13.5 tag. Some additional REST search queries hit a rate limit; PR-specific searches and direct candidate lookups were also used.

Ruled out astral-sh/uv#3917 and astral-sh/uv#22259 after checking their discussions: both concern `platform_release` values that may not parse as versions, not operand order for valid Python versions. The “reversed marker” hit astral-sh/uv#14919 led to astral-sh/uv#14970, a fix for entry-point shebang handling rather than marker evaluation.
