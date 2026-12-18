# Support `astral-mirror-url` in uv.toml (config equivalent of `UV_ASTRAL_MIRROR_URL`)

Issue astral-sh/uv#23921 · **enhancement**

## Summary

The reporter wants to set `astral-mirror-url` once in user- or system-level `uv.toml`, such as `~/.config/uv/uv.toml` or `/etc/uv/uv.toml` on macOS and Linux. Their use case is routing Astral-mirrored downloads through an Artifactory or Nexus proxy repository when IDEs, scheduled jobs, systemd services, and CI images may each launch uv with a different environment.

uv 0.11.14 added the Astral mirror environment override in astral-sh/uv#19206. The Python mirror settings in astral-sh/uv#8695 provide a TOML precedent. The reporter opened draft pull request astral-sh/uv#24004 to add the TOML setting.

## Maintainer feedback

Maintainer zsol considers the TOML setting a reasonable improvement and expects it to be relatively easy to implement.

## Draft response

uv currently reads the Astral mirror URL from `UV_ASTRAL_MIRROR_URL`. For now, set it in the environment that launches uv, such as your IDE, service, or CI job. The Python mirror settings provide a precedent for configuring this in `uv.toml` (astral-sh/uv#8695). The next step is to agree on which configuration scopes `astral-mirror-url` should support and how it should interact with the existing overrides.

## Classification

The Astral mirror override works through its documented environment variable. The report requests a new persistent configuration option in user- and system-level uv.toml, and the existing mirror issues cover different scopes or configuration mechanisms.

## Related

- astral-sh/uv#24004 (open draft pull request) — Support `astral-mirror-url` in uv.toml. The draft adds the key to user and system `uv.toml` and allows project-level settings for CPython, Ruff, and ty. For `uv self update`, it reads the key from user or system configuration or an explicit `--config-file`. `UV_ASTRAL_MIRROR_URL` takes precedence over the TOML key, and `python-install-mirror` takes precedence over both for CPython.
- astral-sh/uv#18525 (closed issue) — Add support for customizing Astral mirror URLs. Requested the same Astral mirror base-URL override for proxy repositories in isolated environments and explicitly proposed a single environment variable. It was closed by astral-sh/uv#19206.
- astral-sh/uv#19206 (merged pull request) — Add Astral mirror URL override. Introduced UV_ASTRAL_MIRROR_URL for Astral-mirrored metadata and artifacts in uv 0.11.14. Its implementation reads the override from the environment.
- astral-sh/uv#8186 (closed issue) — Make UV_PYTHON_INSTALL_MIRROR configurable in uv.toml. Requested user-scoped uv.toml equivalents for the CPython and PyPy mirror environment variables, a direct precedent for the configuration layer. Its scope was managed Python installations.
- astral-sh/uv#8695 (merged pull request) — Make Python and PyPy install mirrors configurable in uv.toml. Closed astral-sh/uv#8186 by adding python-install-mirror and pypy-install-mirror, with environment variables taking precedence over file values. These settings control the individual interpreter download sources.
- astral-sh/uv#8166 (closed issue) — Make UV_PYTHON_INSTALL_MIRROR configurable in pyproject.toml. The reporter's precedent requested a file-based Python mirror setting. Its discussion raised the distinction between project configuration and user or system configuration.

## Supporting evidence

- The uv 0.11.14 release notes list the Astral mirror URL override. `crates/uv-static/src/env_vars.rs` documents that `UV_ASTRAL_MIRROR_URL` replaces the `https://releases.astral.sh` base URL for mirrored metadata and artifacts, and `crates/uv-static/src/lib.rs` reads it from the process environment. [Release notes](https://github.com/astral-sh/uv/releases/tag/0.11.14)
- The current checkout uses that environment reader in the managed Python, binary download, and self-update paths. `uv.schema.json` lists `python-install-mirror` and `pypy-install-mirror` and has no `astral-mirror-url` entry. The environment variable documentation identifies the more specific CPython and self-update overrides. [Environment variable reference](https://docs.astral.sh/uv/reference/environment/#uv_astral_mirror_url)
- uv discovers `uv.toml` at user and system scope. Its configuration documentation gives environment variables precedence over persistent settings. [Configuration files](https://docs.astral.sh/uv/concepts/configuration-files/)

## Implementation review

The draft adds a `uv python list` test for precedence among user configuration, project configuration, and the environment variable. The Ruff and ty binary cache is keyed by tool, version, and platform. The draft retains those keys while allowing projects to choose a mirror, so review should account for cache reuse across projects with different mirror settings.

## Search scope

Searched open and closed issues through authenticated gh for the exact setting and environment variable, releases.astral.sh, the Python mirror keys, and variants for persistent configuration, user and system scope, private release mirrors, and Artifactory/Nexus proxy repositories. PR keyword search returned issues or empty results, so I searched titles across all open PRs and open, closed, and merged PRs created since March 6, 2026, then checked linked PRs, comments, and the 0.11.14 release notes. Ruled out astral-sh/uv#22267 (standalone installer support), astral-sh/uv#22264 and astral-sh/uv#22373 (self-update logging), and astral-sh/uv#23585 (Ruff and ty download mirror selection).
