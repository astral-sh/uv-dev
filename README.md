# Duplicate uv and uvx binaries on the machine

Issue: astral-sh/uv#23771

Classification: duplicate

## Summary

The reporter says an Antigravity CLI setup moved `~/.local/bin` ahead of `/usr/bin` on Fedora. The shell then ran a user-local uv 0.9.5 rather than Fedora's uv 0.13.13 and reported an unknown `system-certs` field in `/etc/uv/uv.toml`. Removing the user-local `uv` and `uvx` and running `rehash` resolved the problem. The report is informational and does not request a change.

astral-sh/uv#15345 is the closest precedent for an older `uv` taking precedence on `PATH`. astral-sh/uv#21035 covers the same certificate-setting mismatch across uv versions, and astral-sh/uv#13859 tracks broader third-party installer guidance.

## Draft response

This is the same PATH shadowing as astral-sh/uv#15345. With `~/.local/bin` first, your shell found uv 0.9.5 instead of Fedora's 0.13.13. The `system-certs` setting was added in 0.11.0, so 0.9.5 does not recognize it in `/etc/uv/uv.toml`. If this happens again, run `type -a uv uvx` and `uv --version` in a fresh shell. Keep the Fedora binaries first on `PATH`, or remove the user-local copies once you've confirmed they're the obsolete ones.

## Classification

The same underlying issue was diagnosed in astral-sh/uv#15345: an older executable earlier on `PATH` ran instead of a newer installed copy, and removing the stale binaries resolved the mismatch. The third-party PATH reorder and system configuration diagnostic are additional triggers and evidence, not evidence of a regression or of Fedora's 0.13.13 rejecting a key it supports. The report does not establish which installer originally put the old copies in `~/.local/bin`.

## Related

- astral-sh/uv#15345 (closed issue) — **Version Mismatch Between uv --version and Installed Version Using curl Installer**. A maintainer confirmed an older uv earlier on `PATH`; removing stale `uv` and `uvx` copies resolved it. This is the closest precedent, although the mismatch was noticed after a uv installation rather than after a third-party PATH reorder.
- astral-sh/uv#21035 (open issue) — **No migration path for native-tls -> system-certs with pinned environments**. It covers the same `system-certs` key in a global `uv.toml` being read by mixed uv versions, but the older versions there are intentionally pinned rather than selected by accident.
- astral-sh/uv#13859 (open issue) — **3rd party install scripts using uv frequently shadow previously-standalone-installed uv**. It tracks guidance for third-party installers that change which uv runs. Those installers put a new uv on the machine; this report says a PATH reorder exposed an already-present copy.
- astral-sh/uv#18550 (merged pull request) — **Upgrade reqwest to 0.13**. It introduced `system-certs` in uv 0.11.0 and retained `native-tls` as the deprecated spelling. It explains the version boundary, not why the shell chose the old binary.
- astral-sh/uv#23446 (merged pull request) — **Warn and skip unknown settings in uv configuration files**. Shipped in 0.13.14, it makes uv warn about unknown keys and continue applying known settings. It neither changes shell command lookup nor adds recognition of `system-certs` to 0.9.5.

## Supporting evidence

The `uv-settings` source at tag 0.9.5 defines `native-tls` but not `system-certs`; tag 0.13.13 defines both. The 0.11.0 changelog (March 23, 2026) records the introduction of `system-certs`, and the configuration docs identify `/etc/uv/uv.toml` as a system-level config path on Linux. The 0.13.13 release (December 4, 2026) predates the unknown-key handling change, which shipped in 0.13.14 on December 10, 2026. That change still warns on unknown keys; it is not a remedy for running an obsolete executable.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with authenticated GitHub CLI calls. Literal searches covered `uv`/`uvx`, `~/.local/bin` and `/usr/bin`, Antigravity, `0.9.5`, `unknown field`, `system-certs`, and `/etc/uv/uv.toml`. Conceptual searches covered command shadowing, PATH precedence, version mismatches, third-party installers, and shared config across mixed versions. Fix-oriented checks covered installer warnings, self-update receipt handling, the `native-tls` rename, and unknown-key handling; PR listings, linked discussions, and release notes supplemented PR text searches. astral-sh/uv#21837 and astral-sh/uv#12101 were ruled out because they describe false installer shadowing warnings, not a real older binary winning PATH lookup. astral-sh/uv#9858 corroborates PATH ordering but focuses on self-update and installation documentation rather than the stale-version mismatch resolved in astral-sh/uv#15345.
