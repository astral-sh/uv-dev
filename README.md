# `uv tool upgrade --all` reports “Nothing to upgrade” on Windows despite outdated tools

Issue astral-sh/uv#24061

## Summary

The reporter ran `uv tool upgrade --all` on Windows x86-64 with uv 0.14.0 (`5fa93ac02`) on December 18, 2026 at 02:59 UTC. It exited successfully with `Nothing to upgrade` and no exact-pin hint. A subsequent `uv tool list` still showed Ruff 0.17.7 and ty 1.4.0. The reporter expected Ruff 0.17.8 and ty 1.5.0 and observed that an isolated unpinned Ruff installation upgraded on Linux with the same uv version. PyPI lists non-yanked `win_amd64` wheels for both newer versions, uploaded before the reported run.

## Windows index findings

The reporter’s verbose output shows uv reading the Windows user configuration and revalidating its cached response for ty on the Aliyun PyPI mirror. The mirror returned a not-modified response, and uv resolved the same versions already installed, Ruff 0.17.7 and ty 1.4.0. The reporter also found that the Aliyun Ruff index had a December 11 `Last-Modified` header, before the December 17 release. With uv 0.14.0, the reporter resolved Ruff 0.17.8 and ty 1.5.0 against the Tsinghua and BFSU mirrors. A full tool upgrade after switching mirrors remains unverified.

## Classification

Initial triage classified the silent no-op as a bug report while release eligibility on the affected machine was unknown. The reporter’s comparison points to stale package listings on the configured Aliyun mirror, and the available evidence leaves no confirmed uv defect. The controlled cutoff experiment documents another way to get the same message.

## Reproduction

**Original controlled reproduction outcome `needs_more_information`.** Both unpinned tools upgraded on Linux and with the reported Windows binary under Wine. A saved cutoff produced the same symptom on both test platforms. The controlled runs used staged indexes, and the reporter’s native Windows follow-up supplies the mirror evidence above.

Used isolated tool, bin, and cache directories with `UV_NO_CONFIG=1`. The staged fixture used the published wheels with their PyPI upload timestamps. Linux runs used a loopback HTTP index. Windows-binary runs used an on-disk simple index under Wine 9.0 on the Linux host. Each index initially exposed only Ruff 0.17.7 and ty 1.4.0, then exposed Ruff 0.17.8 and ty 1.5.0 at the same index URL after installation. The original requirements were unpinned, as confirmed by `uv tool list --show-version-specifiers` and the fixture receipts.

```text
uv tool install ruff --index-url <staged-index> --python <python>
uv tool install ty --index-url <staged-index> --python <python>
uv tool list --show-version-specifiers
# Publish Ruff 0.17.8 and ty 1.5.0 at the same index URL.
uv tool upgrade --all
uv tool list
```

- On Linux x86-64 with CPython 3.12.3, both the installed uv 0.13.12 and the official uv 0.14.0 binary upgraded Ruff to 0.17.8 and ty to 1.5.0. Both tools also upgraded with 0.14.0 after installation with 0.13.12 and `UV_PREVIEW_FEATURES=tool-install-locks` enabled throughout. The equivalent preview run under Wine stalled during setup. The report gives no last known-good Windows version.
- The reported Windows x86-64 build (`5fa93ac02`) with CPython 3.12.16 installed both older Windows wheels, upgraded both after staging the new wheels, and listed Ruff 0.17.8 and ty 1.5.0 afterward. This exercised the Windows executable under Wine with a local index. The affected Windows installation and its network and index settings were unavailable.
- With uv 0.14.0 on Linux and Windows under Wine, adding `--exclude-newer 2026-12-17T09:00:00Z` to both install commands saved a cutoff before both new wheels were uploaded. After staging them, the bare `uv tool upgrade --all` exited 0, printed `Nothing to upgrade` without a pin hint, and left both older versions installed. On both platforms, `uv tool upgrade --all --exclude-newer false` upgraded both tools.

The relevant integration tests are in `crates/uv/tests/tool/tool_upgrade.rs`. `tool_upgrade_all` installs unpinned Babel and python-dotenv from an older index, adds an invalid tool directory, then checks that `--all` using the newer index warns about that directory and upgrades both valid tools. `tool_upgrade_all_tool_install_locks` installs unpinned Babel with `tool-install-locks` enabled and asserts that `--all` upgrades it from the newer index with preview still enabled. `tool_upgrade_recomputes_relative_exclude_newer` installs Black with a three-week cooldown, advances the test clock, and checks both the upgrade and the recomputed cutoff in the receipt. `tool_upgrade_settings` verifies that a saved `lowest-direct` mode yields a successful no-op for a named tool and that `--resolution=highest` permits the upgrade.

## Related

- astral-sh/uv#22497 reported the same message on macOS with uv 0.13.0 and the `tool-install-locks` preview enabled. The fix in astral-sh/uv#22498 drops installed-version preferences for packages selected for upgrade and is included in uv 0.14.0.
- astral-sh/uv#19704 reported a no-op for named tool upgrades on Windows with uv 0.11.19 after `uv tool list --outdated` showed newer versions. An `@latest` reinstall updated one tool. The thread established no shared cause.
- astral-sh/uv#22468 describes a saved `exclude-newer` cooldown remaining in effect after global configuration changes. A maintainer confirmed that upgrades retain install-time settings. The open proposal astral-sh/uv#22493 demonstrates the same output with that specific setup.
- astral-sh/uv#15665 led to the exact-pin diagnostic in astral-sh/uv#16081. A release cutoff or version range can leave the tool unchanged without triggering that diagnostic.
- astral-sh/uv#22499 persists explicit settings overrides after a no-op upgrade. The reported invocation supplied no explicit override.
- astral-sh/uv#18522 led to astral-sh/uv#18586 aligning `uv tool list --outdated` with installed settings. The reporter used plain `uv tool list` to check installed versions.
- astral-sh/uv#21058 led to astral-sh/uv#21368 warning about invalid tool directories and continuing with valid tools. astral-sh/uv#11930, astral-sh/uv#21980, and astral-sh/uv#17548 concern stale executables after file-in-use errors. This report gives unchanged installed package versions and no preceding upgrade error.
