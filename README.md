# Reversed `~=` marker (version on the left) is evaluated with the operands swapped

Issue: astral-sh/uv#23603

Classification: bug

## Summary

When the version literal is on the left of `~=` and a Python version marker is on the right, `uv pip install --dry-run` selects the opposite dependencies to pip. All three reported expressions reproduce on uv 0.13.5 and the installed uv 0.13.12 using CPython 3.12.15.

## Classification

This is a marker-evaluation compatibility bug, not a request for new syntax. The observed discrepancy can both include an inapplicable dependency and omit an applicable one. Warning and ignoring the condition, as uv does for string markers, would still select dependencies that pip skips here. The existing negation test dates to 2024, so the evidence does not point to a recent regression. Prior triage found no duplicate.

## Reproduction

**Outcome: reproducible.** Tested on Ubuntu 24.04.5 LTS (Linux x86_64), with managed CPython 3.12.15, uv 0.13.12 from `PATH`, uv 0.13.5 from PyPI, and pip 26.3. Both uv versions and pip targeted the same fresh virtual environment with no `six` installed. The run used a temporary home and caches, an explicit public PyPI index, and no project configuration.

Setup, starting with uv 0.13.12 on `PATH`:

```sh
scratch=$(mktemp -d)
cd "$scratch"
mkdir home tmp
export HOME="$scratch/home" TMPDIR="$scratch/tmp"
export UV_CACHE_DIR="$scratch/cache" UV_PYTHON_INSTALL_DIR="$scratch/python"
uv --no-config python install --no-bin cpython@3.12.15
uv --no-config venv --managed-python --no-python-downloads --python 3.12.15 .venv
uv --no-config venv --managed-python --no-python-downloads --python 3.12.15 .historical
uv --no-config pip install --python .venv/bin/python --index-url https://pypi.org/simple 'pip==26.3'
uv --no-config pip install --python .historical/bin/python --index-url https://pypi.org/simple 'uv==0.13.5'
```

Run these three commands, then repeat them with `.historical/bin/uv` in place of `uv`:

```sh
uv --no-config pip install --python .venv/bin/python --index-url https://pypi.org/simple --dry-run "six ; '3.9' ~= python_full_version"
uv --no-config pip install --python .venv/bin/python --index-url https://pypi.org/simple --dry-run "six ; '3.12.99' ~= python_full_version"
uv --no-config pip install --python .venv/bin/python --index-url https://pypi.org/simple --dry-run "six ; '3.9' ~= python_version"
```

For the comparison, pass the same requirements to pip:

```sh
.venv/bin/python -m pip --isolated install --index-url https://pypi.org/simple --dry-run "six ; '3.9' ~= python_full_version"
.venv/bin/python -m pip --isolated install --index-url https://pypi.org/simple --dry-run "six ; '3.12.99' ~= python_full_version"
.venv/bin/python -m pip --isolated install --index-url https://pypi.org/simple --dry-run "six ; '3.9' ~= python_version"
```

| Marker | uv 0.13.5 and 0.13.12 | pip 26.3 |
| --- | --- | --- |
| `'3.9' ~= python_full_version` | Would install `six==1.17.0` | Skips `six`; marker does not match |
| `'3.12.99' ~= python_full_version` | Would make no changes | Would install `six==1.17.0` |
| `'3.9' ~= python_version` | Would install `six==1.17.0` | Skips `six`; marker does not match |

As controls, uv 0.13.12 also selects `six` for `python_full_version ~= '3.9'` and skips it for `python_full_version ~= '3.12.99'`. Thus the two literal-left cases give the same results as their swapped forms in uv. In pip 26.3's vendored marker evaluator, the right operand supplies the specifier version and the left operand is the candidate: for example, `'3.9' ~= python_full_version` tests `3.9` against `~=3.12.15`.

### Implementation and test coverage

In the checkout, `crates/uv-pep508/src/marker/parse.rs:344` dispatches a quoted left operand and version marker on the right to `parse_inverted_version_expr`. That function calls `invert()` at `crates/uv-pep508/src/marker/parse.rs:609` and constructs a specifier from the literal at `crates/uv-pep508/src/marker/parse.rs:639`. `MarkerOperator::invert()` maps `TildeEqual` to itself at `crates/uv-pep508/src/marker/tree.rs:309`, consistent with the observed equivalence between operand orders. The reversed string comparison follows a separate warning path at `crates/uv-pep508/src/marker/parse.rs:347`.

`test_marker_negation` at `crates/uv-pep508/src/marker/tree.rs:3747` expects both `'3.6' ~= python_version` and `python_version ~= '3.6'` to negate to `python_version < '3.6' or python_version != '3.*'`. It encodes the normalization rather than checking pip-compatible evaluation. The integration test search under `crates/uv/tests/` and `crates/uv-client/tests/it/` did not find a literal-left `~=` case for either Python marker.

## Related

- astral-sh/uv#19782 (merged) — Fixed a panic for reversed `~=` on a string marker such as `"3" ~= sys_platform` by warning and ignoring it. Shipped in uv 0.11.21 on June 11, 2026. The diff leaves the adjacent version-marker branch unchanged, so it neither fixes nor tracks the wrong Boolean result for version markers.
- astral-sh/uv#5898 (merged) — The August 9, 2024 marker-tree rewrite added a negation test that gives `'3.6' ~= python_version` and `python_version ~= '3.6'` the same meaning. This is evidence of the longstanding behavior and identifies a test expectation to revisit; the PR addressed marker representation and simplification, not compatibility for reversed `~=`.
- astral-sh/uv#2247 (closed) — Also reported a pip discrepancy for a Python version marker with the literal on the left. In that case uv 0.1.15 rejected an unspaced ordered comparison at parse time; this report uses spaced syntax that parses and evaluates incorrectly.
- astral-sh/uv#2273 (merged) — Closed astral-sh/uv#2247 on March 7, 2024 by fixing tokenization when an operator immediately precedes a variable. It did not change how a parsed `~=` expression is evaluated.

## Search scope

Prior triage searched open and closed issues and pull requests for both Python marker keys, reversed or inverted operands, compatible-release comparisons, and the parser and operator names. It also checked candidate patches, source history, the 0.11.21 release notes, and the 0.13.5 tag. Some additional REST search queries hit a rate limit; pull request searches and direct candidate lookups were also used.

Ruled out astral-sh/uv#3917 and astral-sh/uv#22259 after checking their discussions: both concern `platform_release` values that may not parse as versions, not operand order for valid Python versions. The “reversed marker” hit astral-sh/uv#14919 led to astral-sh/uv#14970, a fix for entry-point shebang handling rather than marker evaluation.
