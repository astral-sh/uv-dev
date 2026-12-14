# `uv pip install` appears to ignore or misparse `python_version == '3.11\\'` marker on Python 3.13

Issue: astral-sh/uv#23733

Classification: duplicate

## Summary

On Windows 11 with uv 0.13.7 and Python 3.13.9, the reporter runs `uv pip install --dry-run "six; python_version == '3.11\\'"`. uv reports that it would install `six==1.17.0` without a diagnostic. The reporter expects uv to skip the requirement or flag the invalid comparison. The pip example uses a valid, matching `3.13` marker in a different environment, so it does not establish how pip handles the malformed input.

A maintainer confirmed that astral-sh/uv#23732 covers the same behavior and that uv intentionally ignores the invalid version comparison. With no other marker terms, the requirement becomes unconditional; uv is not matching Python 3.11 against Python 3.13. The older wildcard-whitespace and containment reports cover adjacent cases, not a shipped fix for this behavior.

## Draft response

The backslashes shown make the quoted value invalid as a Python version. When uv receives that value, it drops the comparison instead of rejecting the requirement, so `six` is treated as unconditional. It isn't matching `3.11` against `3.13`. This is the same behavior reported with a different invalid version value in astral-sh/uv#23732; let's track both examples there. To make `six` apply only to Python 3.11, use `uv pip install --dry-run "six; python_version == '3.11'"`.

## Classification

Duplicate of astral-sh/uv#23732. The trailing backslashes and the wildcard with a missing dot are different malformed version values, but both fail in `parse_version_expr` and leave the positional requirement unconditional without a default diagnostic. Maintainer zsol confirmed that ignoring the invalid comparison is intentional. The fallback is present in the reported 0.13.7 source and the 0.13.15 checkout; the whitespace-only patch was not merged, and the merged fixes inspected address other paths. This is not a demonstrated regression from a shipped fix.

## Maintainer guidance

In the December 14, 2026 discussion on astral-sh/uv#23733, zsol opposed rejecting invalid markers and version specifiers during normal resolution because doing so could break installs for end users. Warnings are less disruptive, but the maintainer considered them actionable only for the top-level project, where the user can edit their own `pyproject.toml`.

The maintainer favored upload-time validation (a warning or rejection in `uv publish`, on PyPI, or both) as the highest-impact option for the effort. A separate proposal for `uv publish` validation would need maintainer consensus. Other options discussed were an opt-in strict mode, which would be a substantial undertaking, and a separate `pyproject.toml` linter. The discussion did not commit to any of these changes.

## Related

- astral-sh/uv#23732 (open at triage) — Maintainer-confirmed duplicate match. `uv pip install --dry-run` schedules the package on Python 3.13.9 without warning when `python_version == '3.1*'` fails the same version-pattern parse. The trigger there is a wildcard with a missing dot rather than backslashes.
- astral-sh/uv#23659 (closed, not planned) — `uv pip compile` makes `python_version == "2.* "` unconditional on uv 0.13.13 through the same fallback. Its trigger is whitespace after an otherwise valid wildcard, so accepting that whitespace would not address these backslashes.
- astral-sh/uv#23731 (open issue) — Same dry-run symptom for comma-separated `python_version in ...` input, but parsing starts in the separate version-containment branch. It is not the canonical issue for equality comparisons.
- astral-sh/uv#23660 (closed, unmerged PR) — Proposed allowing whitespace after `.*` for astral-sh/uv#23659 while retaining rejection of non-whitespace suffixes. It did not change the shared fallback or ship a fix.
- astral-sh/uv-dev#3400 (open PR) — Linked implementation for astral-sh/uv#23659 with compile, lock, and sync coverage. It accepts only trailing ASCII whitespace after `.*` and leaves the invalid-suffix fallback out of scope.

## Supporting evidence

- Positional package arguments go through `RequirementsTxtRequirement::parse`, then the ordinary PEP 508 requirement parser; this is not a `LenientRequirement` rewrite (`crates/uv-requirements/src/sources.rs:215`, `crates/uv-requirements-txt/src/requirement.rs:70`).
- The quote scanner stops at the matching quote and retains intervening backslashes. For both malformed equality values, the PEP 440 `VersionPattern` parser rejects the unexpected suffix. `parse_version_expr` reports `Pep440Error` and returns `None`, not a hard parse error. With no other terms, the requirement's marker defaults to `MarkerTree::TRUE` (`crates/uv-pep508/src/marker/parse.rs:108`, `crates/uv-pep440/src/version.rs:1999`, `crates/uv-pep508/src/marker/parse.rs:551`, `crates/uv-pep508/src/lib.rs:1045`, `crates/uv-pep508/src/marker/tree.rs:775`).
- The marker reporter writes to internal tracing when enabled, not to the normal warning output, and default CLI tracing is off (`crates/uv-pep508/src/lib.rs:371`, `crates/uv/src/lib.rs:194`). This explains the reported lack of a default diagnostic. The tagged 0.13.7 source and the 0.13.15 checkout at `4beab08` share this parse fallback. This is source confirmation for the literal input, not a rerun of the Windows command or a claim about PowerShell argument handling.

## Search scope

Searched astral-sh/uv open and closed issues and open, closed, and merged PRs with authenticated `gh`: literal `python_version`, the backslash and wildcard values, `--dry-run`, and the PEP 440 warning fragments; then ignored/non-matching markers, unconditional dependencies, missing diagnostics, invalid versions, wildcard normalization, and lenient specifier repair. Followed comments and linked PRs, checked the tagged parser, and filtered recent PR listings by title because PR text search returned no matches even for broad controls.

Ruled out astral-sh/uv#23603 and astral-sh/uv#23636 (reversed `~=` operand handling), astral-sh/uv#14271 (normalization of valid wildcard versions), and astral-sh/uv#23454 and astral-sh/uv#23678 (specifier repair and metadata parsing rather than the positional marker's failed comparison). The version-containment history in astral-sh/uv#21310 and astral-sh/uv#21311 does not fix equality comparison failures.
