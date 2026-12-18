# uv tool upgrade --all reports "Nothing to upgrade" on Windows despite outdated tools

Issue: astral-sh/uv#24061

Classification: bug

## Summary

On Windows x86-64 with uv 0.14.0 (`5fa93ac02`), `uv tool upgrade --all` exited successfully with `Nothing to upgrade`. The reporter expected Ruff 0.17.7 to upgrade to 0.17.8 and ty 1.4.0 to upgrade to 1.5.0. A subsequent `uv tool list` showed the old versions, and the upgrade emitted no pin hint. The reporter says both releases were published before the December 18 run and that an isolated, unpinned Ruff install upgraded successfully on Linux with the same uv version.

The closest prior report was a tool-lock resolver bug whose fix is present in uv 0.14.0. A separate Windows report had the same no-op with named tools, and a saved release cutoff can produce the same message. The cause of this report remains open.

## Draft response

uv 0.14.0 includes the fix for the earlier tool-lock upgrade issue, astral-sh/uv#22498. Could you share the redacted output of `uv tool upgrade --all -v` and `uv tool list --show-version-specifiers` from the affected Windows machine, along with any `exclude-newer`, `exclude-newer-package`, or preview settings you use? Upgrades respect the requirements and settings saved at install time. The verbose output will help us see which tools uv considered and which versions it could use.

## Classification

The report describes a silent no-op in existing upgrade behavior where two installed tools stayed unchanged after newer releases became available. The closest historical fix is present in uv 0.14.0, and the closest open reports cover different triggers. The effective Windows settings, release eligibility, and any recurrence of the earlier mechanism still need verification.

The Linux comparison uses a different installation. The report leaves the original install requirements, effective index settings, and interpreter compatibility unspecified.

## Related

- astral-sh/uv#22497 (closed issue). Bug: `uv tool upgrade --all` reports `Nothing to upgrade` despite outdated tools. The same command reported a successful no-op while an unpinned tool had an update. This uv 0.13.0 report used the tool-install-locks preview on macOS and was closed by astral-sh/uv#22498. The Windows report leaves its preview settings unspecified.
- astral-sh/uv#22498 (merged pull request). Respect upgrades for installed-package preferences in tool upgrades. Fixed astral-sh/uv#22497 by dropping installed-version resolver preferences for packages selected for upgrade. The fix merged on October 12, 2026, and the resolver code is present in uv 0.14.0.
- astral-sh/uv#19704 (closed issue). Issue with tool versioning. On Windows with uv 0.11.19, `uv tool update` for two named tools reported `Nothing to upgrade` after `uv tool list --outdated` showed newer versions. An `@latest` reinstall updated one tool. The thread established no cause or shared mechanism with the current report.
- astral-sh/uv#22468 (open issue). Bug: `uv tool upgrade` doesn't respect changes to the global `exclude-newer` setting. A saved `exclude-newer` cooldown can leave recent releases ineligible after a global config change. A maintainer confirmed that upgrades intentionally retain install-time settings. The Windows report leaves its cutoff settings unspecified.
- astral-sh/uv#22493 (open pull request). Re-resolve exclude-newer from config on tool upgrade. This proposal for astral-sh/uv#22468 reproduces the same message with a saved cooldown after a global configuration change, which is a specific prerequisite still unverified here.

## Supporting evidence

- In the 0.14.0 tag, `crates/uv-tool-commands/src/upgrade.rs` emits `Nothing to upgrade` when the tool set is empty or the upgrade loop records no changes. Its debug log records each tool considered and each no-op, so a verbose run can distinguish these paths.
- The previous exact-pin diagnostic was added in astral-sh/uv#16081 for astral-sh/uv#15665. The shipped source checks exact version pins in the saved requirements and constraints. Version ranges and release cutoffs can block upgrades without that hint.
- The 0.14.0 release commit descends from the fix in astral-sh/uv#22498. The tagged resolver still clears installed-version preferences for a full upgrade. The checkout also contains a regression test for `uv tool upgrade --all` with `tool-install-locks` enabled.
- astral-sh/uv#22499 saves resolved settings after a no-op upgrade, including an explicit cutoff override. The current report describes an invocation without an explicit override.
- astral-sh/uv#18586 aligned `uv tool list --outdated` with installed settings for astral-sh/uv#18522. The current report uses plain `uv tool list` to confirm the installed versions. astral-sh/uv#21368 fixed the invalid-directory case in astral-sh/uv#21058 by warning, skipping the directory, and continuing with valid tools. astral-sh/uv#11930 and its linked proposal, astral-sh/uv#21980, concern stale executables after a file-in-use error, as does astral-sh/uv#17548. This report shows unchanged installed package versions with no preceding upgrade error reported.

## Search coverage

Searched open and closed issues and open, closed, and merged pull requests with authenticated gh for `Nothing to upgrade`, `uv tool upgrade --all`, Windows, both package/version pairs, and `5fa93ac02`. Broader searches covered tool upgrades that leave versions unchanged and missing pin hints. Separate fix searches covered receipts, `exclude-newer`, indexes, executable locks, and preview resolver preferences. PR keyword searches returned no hits, so I checked the all-state PR listing, followed closing and cross-reference links, and checked the 0.14.0 source. The report in astral-sh/uv#18522 led to a fix for `tool list --outdated`, astral-sh/uv#21058 involved tool directory enumeration, and astral-sh/uv#17548 involved a failed replacement of a running executable before a retry. Those triggers differ from the reported sequence.
