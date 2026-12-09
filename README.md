# Stabilize `venv-redirect-files`

Issue: astral-sh/uv#23664

Classification: enhancement

## Summary

The issue asks to make PEP 832 `.venv` redirect-file support stable and remove the experimental warning. Preview support shipped in uv 0.13.9 via astral-sh/uv#21822, and astral-sh/uv#23538 fixed symlink-relative paths in 0.13.13. The invalid-file report and its proposed fix, astral-sh/uv#23386 and astral-sh/uv#23542, do not track stabilization. No earlier item was found that tracks removing the preview warning for valid redirects.

## Draft response

uv already follows valid `.venv` redirect files without `--preview-features venv-redirect-files`; that flag suppresses the experimental warning. The Python Packaging Council accepted PEP 832 on December 2, 2026 (python/packaging-council#19). The next step is to remove the warning from both project environment resolution and Python discovery, and review how invalid `.venv` files should be handled once the preview option is retired. That case is tracked separately in astral-sh/uv#23386.

## Classification

This is an enhancement: it asks to graduate existing, warning-by-default support after PEP acceptance. The warning is intentional at the current preview stage, and the report does not describe incorrect behavior or a regression. The invalid-file failure and the shipped symlink-relative path fix are separate correctness issues, not earlier requests to stabilize the feature.

## Related

- astral-sh/uv#21822 (merged) — Introduced consumption of PEP 832 `.venv` redirect files in preview, shipped in uv 0.13.9 on November 17, 2026. It establishes the behavior to stabilize, not a decision to remove the warning.
- astral-sh/uv#23386 (open) — Tracks redirect-specific failures for empty or invalid `.venv` files during project environment resolution without preview flags. A maintainer identified the empty-file error as a bug and it was split out from astral-sh/uv#23340. This is an invalid-input issue, not a request to stabilize valid redirects.
- astral-sh/uv#23542 (open) — Proposes fallback handling for invalid redirects in project environment resolution and Python discovery with the preview flag off. It explicitly targets astral-sh/uv#23386 and does not remove the warning or graduate the feature.
- astral-sh/uv#23538 (merged) — Fixed resolution of relative targets in symlinked redirect files by using the physical redirect file's parent directory. The fix shipped under Preview features in uv 0.13.13 on December 4, 2026; it did not stabilize redirect files.

## Supporting evidence

- The Packaging Council announced acceptance on December 2, 2026, in python/packaging-council#19 and in post 216 of the PEP discussion. The public PEP header still read “Draft” when checked. The Council distinguished acceptance from Final status, which it said could follow after three projects ship an implementation.
- `resolve_project_env` in `crates/uv-environment-operations/src/lib.rs:442` and `virtualenv_from_working_dir` in `crates/uv-python-discovery/src/virtualenv_discovery.rs:104` both read and validate redirects before checking `VenvRedirectFiles`. The check controls the warning, not whether a valid redirect is used. The preview reference generator at `crates/uv-dev/src/generate_preview_features_reference.rs:443` describes the same behavior.
- Before removing the preview option, decide how to handle existing uses of the feature name in flags or configuration. Keep that compatibility decision distinct from deciding what diagnostics stable support should emit for invalid redirects.

## Search scope

Searched open and closed astral-sh/uv issues and open, closed, and merged PRs with `gh`, supplementing keyword search with text filtering over all-state issue and PR listings. Searched the literal flag name, PEP number, warning and invalid-file error fragments, and `read_venv_redirect`; separately looked for graduation, default support, and warning removal using virtual environment discovery and preview vocabulary. Searched fix history for invalid `.venv` handling and symlink-relative resolution, and followed references and maintainer comments. The listing fallback covered issues back to March 18, 2026, and PRs back to September 17, 2026, before the original preview PR was opened.

astral-sh/uv#23340 was ruled out as a match because its main discussion concerns replacing incompatible external environments. The unmerged astral-sh/uv#23387 and astral-sh/uv#23416 targeted the invalid-file report, not stabilization. astral-sh/uv#23546 only clarified a comment about symlink resolution; astral-sh/uv#22901 concerns cache lookup for centralized environments.
