# `uv pip install` does not reject or filter `python_version == '3.1*'` on Python 3.13

Issue: astral-sh/uv#23732

Classification: bug

## Summary

On uv 0.13.7 with Python 3.13.9 on Windows 11, the reporter says that
`uv pip install --dry-run "six; python_version == '3.1*'"` plans to install `six`
without warning, while pip skips it. The closest precedent is a wildcard comparison
with trailing whitespace; a separate open report shows the same unconditional
result with malformed version containment. Neither addresses a missing dot in a
`python_version` equality comparison.

## Draft response

`3.1*` is not a valid Python version prefix. The wildcard suffix is `.*`. In this
case, uv discards the invalid comparison and treats `six` as unconditional, with
no warning in normal CLI output. The bug is that the invalid condition is
dropped, not that Python 3.13 matches the prefix. To target Python 3.1 only, use
`six; python_version == '3.1'` for now.

## Classification

This is a correctness bug, not a request to support `3.1*`. The PyPA dependency
specifier specification allows installers to reject an invalid version operand or
fall back to string comparison. Neither would make `3.13` equal to `3.1*`.
Instead, uv drops the only condition and plans an unconditional install. The
related reports and fixes cover different inputs or parser paths. No prior fix for
this marker, or evidence of a regression, was found.

## Related

- astral-sh/uv#23659 (closed, not planned): `uv pip compile` drops a `python_version` equality marker when whitespace follows an otherwise valid `.*`. It reaches the same discarded-comparison fallback, but the input here is missing the dot.
- astral-sh/uv-dev#3400 (open): The proposal for astral-sh/uv#23659 consumes trailing ASCII whitespace only after recognizing `.*`. It does not accept `3.1*` or change the handling of an invalid marker.
- astral-sh/uv#23731 (open): The same install dry-run symptom on Python 3.13, but the operand fails the version-list parser for `in`. The containment-specific discussion in astral-sh/uv#21310 does not cover malformed equality markers.

## Evidence

- In both the `0.13.7` tag and the `0.13.15` checkout, `crates/uv-pep440/src/version.rs`
  recognizes `.*`, not a bare trailing `*`. `parse_version_expr` in
  `crates/uv-pep508/src/marker/parse.rs` reports the invalid value and returns no
  expression; requirement parsing in `crates/uv-pep508/src/lib.rs` defaults the
  missing marker to true. `TracingReporter` emits only when built with the
  `tracing` feature, and CLI logging is off by default in `crates/uv/src/logging.rs`.
- This is confirmed from source. The Windows run and the pip comparison are from the report, not an independent reproduction. The parse failure precedes any comparison with the interpreter version.

## Search scope

Searched repository issues and open, closed, and merged pull requests for `3.1*`,
`python_version`, the `Ignoring six` output, dry-run marker filtering, ignored or
unconditional dependencies, missing warnings, and malformed PEP 440 wildcard
parsing. Checked linked discussions, diffs, and the release history for fixes.
astral-sh/uv#23447 repairs missing dots in package version constraints and
astral-sh/uv#23454 keeps that repair from rewriting markers; neither fixes the
marker parser here. astral-sh/uv#23603 looks similar in dry-run output but is an
operand-order bug for `~=`, not a discarded marker.
