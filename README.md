# Proxy index '...' cannot use the same URL as ordinary index '...': how do I properly setup the proxy feature for an open-source project?

Issue: astral-sh/uv#23677

Classification: question

## Summary

The reporter wants company developers to use Artifactory for public projects without putting company URLs in shared lockfiles. Their original `uv lock` failed because the same Artifactory Simple API URL was configured as both an ordinary index and a proxy; the diagnostic reproduces on uv 0.13.13 with a placeholder URL. The reporter reports successful public-project locking and syncing after switching their user-level configuration to `[[proxy-index]]`. An internal project that overrides the PyPI default now fails with a different error: the user-level proxy's PyPI target is missing.

## Reproduction

**Outcome: reproducible.** Reported on macOS 27 with Homebrew uv 0.13.13 on `aarch64-apple-darwin`; the reporter did not specify Python. Tested on Ubuntu 24.04 LTS, Linux x86_64, with CPython 3.12.3, first with the installed uv 0.13.12 and then with the official uv 0.13.13 Linux binary. All locks ran offline using temporary project, configuration, and cache directories.

Use this `pyproject.toml` in a clean directory:

```toml
[project]
name = "proxy-repro"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = []

[[tool.uv.index]]
name = "pypi-simple"
url = "https://pypi.org/simple/"
default = true

[[tool.uv.proxy-index]]
name = "mirror"
url = "https://mirror.example.invalid/simple/"
artifact-base-url = "https://mirror.example.invalid/files/"
proxy-for = "pypi-simple"
```

```sh
UV_DEFAULT_INDEX=https://mirror.example.invalid/simple/ uv lock --offline --no-managed-python --python /usr/bin/python3 --preview-features proxy-index
```

Both releases exit 2:

```text
error: Proxy index `https://mirror.example.invalid/simple/` cannot use the same URL as ordinary index `https://mirror.example.invalid/simple/`
```

The same diagnostic occurs with `UV_INDEX=ordinary-mirror=https://mirror.example.invalid/simple/` instead of `UV_DEFAULT_INDEX`, or with a user `uv.toml` containing an ordinary `[[index]]` named `ordinary-mirror` with the same URL and `default = true`. With none of those declarations, the same project locks successfully. The project-level PyPI default doesn't eliminate the collision in these setups.

On 0.13.13, with only `[project]` left in the fixture, the proxy-only environment in the draft below locks successfully. Adding a bare `UV_DEFAULT_INDEX` pointing to the mirror makes the PyPI URL target unavailable; setting `UV_DEFAULT_INDEX_IS_PROXY=1` restores successful locking. The flag does not resolve a same-URL collision with an ordinary extra index supplied via `UV_INDEX`. A bare `UV_DEFAULT_INDEX` without proxy settings also locks successfully. These checks validate configuration only; they do not test Artifactory downloads or lockfile portability.

Existing integration coverage in `crates/uv/tests/it/proxy_index.rs`:

- `proxy_index_rejects_url_shared_with_ordinary_index` asserts the same offline `uv lock` diagnostic for a shared endpoint declared in both roles, even with a trailing slash on only one URL.
- `proxy_index_url_target_rejects_replaced_default` asserts the missing-upstream diagnostic now reported in the internal project. The test replaces PyPI via `UV_DEFAULT_INDEX`; the reporter replaces it in `pyproject.toml`.
- `proxy_index_migrates_managed_default` verifies that migration rewrites the registry and wheel URLs to PyPI and `files.pythonhosted.org` and that frozen sync succeeds through a mock mirror.

## Maintainer Guidance

The maintainer recommends keeping the proxy in the developer's user-level configuration (for example, `~/.config/uv/uv.toml`) so public repositories and their contributors need no configuration changes. Use a `[[proxy-index]]` entry with the mirror's Simple API and artifact base URLs and `proxy-for = "https://pypi.org/simple"`; no explicit PyPI index is needed. Remove the global ordinary index override if possible. If older uv clients still need a bare mirror default, `UV_DEFAULT_INDEX_IS_PROXY=1` is the migration option, not a way to convert an ordinary extra index.

The reporter found the existing registry configuration in `~/.config/uv/uv.toml`, switched it to `[[proxy-index]]`, removed `publish-url`, and retained `authenticate = "always"`. They report that `uv lock` and `uv sync` appeared to work in the public project. This is a successful local check, not verification that a fresh install can use the lockfile directly from PyPI without the proxy. The original TOML was not supplied, so the exact ordinary declaration that caused the collision is still unverified.

The reporter confirmed that internal projects fetch some packages from the same Artifactory endpoint that are not published on PyPI. In an internal project whose `[[tool.uv.index]]` overrides the PyPI default, `uv lock` now fails with `The proxy index references package index https://pypi.org/simple, which was not found in your configuration`. The user-level proxy is still loaded, but its `proxy-for` URL must match an active index. This is configuration validation before package lookup, not evidence that a private dependency failed to resolve.

The next check is to scope the PyPI proxy to public-project invocations instead of loading it globally, then rerun the internal lock with its existing ordinary Artifactory index. That avoids requiring PyPI to be present in the internal project and avoids declaring the same endpoint in both roles. A PyPI proxy can receive package lookups, but canonicalizing an artifact URL does not make an Artifactory-only file available from PyPI. Internal resolution with the separated configuration has not been tested.

The proxy table explicitly supports `authenticate = "always"` for requests to its Simple API, even though the reporter did not find it in the proxy guide. It does not accept `publish-url`. That setting belongs on an ordinary index for `uv publish --index <name>`; keep that publishing configuration separate if it uses the same endpoint.

## Draft response

That error means uv still sees the Artifactory URL as an ordinary index as well as a proxy. Adding a PyPI default doesn't remove a separate ordinary index declaration, and environment settings take precedence over project config. A one-off `uvx --index` doesn't set a global default for `uv lock`; check your user/system `uv.toml` and shell settings such as `UV_INDEX` and `UV_DEFAULT_INDEX`.

For public repos, leave PyPI as the default and keep the proxy out of the shared project config. Remove the ordinary Artifactory entry from the configuration used for those repos, then set these in your company shell or CI job for public repos:

```sh
export UV_PROXY_INDEX=mirror=https://proxy.example.com/simple/
export UV_PROXY_INDEX_MIRROR_PROXY_FOR=https://pypi.org/simple/
export UV_PROXY_INDEX_MIRROR_ARTIFACT_BASE_URL=https://proxy.example.com/files/
```

Replace the example URLs with your mirror's endpoints. You don't need a `UV_INDEX` entry or an explicit PyPI artifact base; the docs' `private` example is for proxying a separate, non-PyPI upstream. If your existing `UV_DEFAULT_INDEX` is just the mirror URL, 0.13.13 lets you keep it in the public setup with `UV_DEFAULT_INDEX_IS_PROXY=1` (astral-sh/uv#23490). That doesn't convert an extra index from `UV_INDEX` or fix a separate ordinary declaration of the mirror.

For internal repos, keep Artifactory as an ordinary default (`[[tool.uv.index]]` with `default = true`, or `UV_DEFAULT_INDEX` in a shared internal shell or CI profile), without the public PyPI proxy settings. A shared internal profile means you don't have to edit each repo.

One caveat: the proxy must preserve the artifact path after the base URL. If your Artifactory serves files under package/version paths instead of PyPI's hashed paths, changing the base URL won't make the lockfile portable; that case is tracked in astral-sh/uv#23275. Before committing a lock generated through the proxy, verify `uv sync --frozen` without the proxy in a fresh environment with an empty cache.

## Classification

Setup question, not a demonstrated bug or regression. The same-URL error is intentional configuration validation. The reported version supports both a locally scoped PyPI proxy and opt-in conversion of a bare default URL. Switching to the user-level proxy worked for the reporter's public project; the exact old declaration is not known, so eligibility for the bare-default migration was not established. The separate Artifactory path limitation affects portability after validation succeeds; it does not explain the observed diagnostic. No duplicate of the setup question was established.

## Related

- astral-sh/uv#23490 (merged) — Allow a proxy URL as the default index. This is the closest setup match: `UV_DEFAULT_INDEX_IS_PROXY=1` lets 0.13.13 keep a bare mirror default while recording the upstream URLs. It does not convert an ordinary extra index.
- astral-sh/uv#23449 (merged) — Allow `proxy-for` to select an upstream index by URL. A local proxy can target implicit PyPI directly without an ordinary PyPI declaration; a replacement default can leave the URL target unavailable.
- astral-sh/uv#23463 (merged) — Allow configuring proxy indexes with environment variables. Supplies the proxy-only shell configuration for public repositories. The named non-PyPI example configures a separate upstream; it does not convert an existing ordinary mirror.
- astral-sh/uv#23275 (open) — Path-independent artifact mapping. A maintainer confirmed that Artifactory's package/version layout can defeat prefix-only mapping. It is relevant to portability after valid configuration, not to the same-URL error.
- astral-sh/uv#20790 (merged) — Support proxy indexes through reversible artifact URLs. Establishes the separate proxy and upstream roles and the canonical lockfile behavior for a shared public project.
- astral-sh/uv#6349 (closed) — Request for `uv.lock` to support different index URLs across developer machines and CI. Includes the reporter's earlier public-lockfile use case and was closed after proxy support landed, with non-reversible paths moved to astral-sh/uv#23275. It does not track the current configuration error.

## Supporting Evidence

- `CHANGELOG.md:3` and the GitHub release record place the URL target, environment configuration, and bare-default migration in 0.13.13, released December 4, 2026, before this report.
- `crates/uv-distribution-types/src/proxy_index.rs:505` checks whether the proxy URL is already in the ordinary index list or is the ordinary default.
- `crates/uv-distribution-types/src/proxy_index.rs:422` resolves URL targets against configured non-default indexes and the active default. Replacing implicit PyPI leaves a PyPI proxy without a target if no other active index matches that URL.
- `crates/uv-distribution-types/src/index.rs:350` defines the proxy fields and rejects unknown ones; `crates/uv-distribution-types/src/proxy_index.rs:488` applies the configured authentication policy to the proxy. `docs/guides/package.md:153` documents `publish-url` on ordinary indexes.
- `docs/concepts/configuration-files.md:55` describes configuration merging and environment precedence. `docs/concepts/indexes.md:55` documents proxy configuration and the PyPI artifact base; `docs/concepts/indexes.md:152` explains the matching path suffix requirement, and `docs/concepts/indexes.md:169` describes the default-index migration.

## Search Scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh` for the exact same-URL error, `proxy-index`, `proxy-for`, `UV_PROXY_INDEX`, and `UV_DEFAULT_INDEX_IS_PROXY`. Searched separately for ordinary/default index precedence, user-configured indexes, mirrors and portable lockfiles, and Artifactory artifact paths. Checked candidate discussions and their references, PR metadata, and the 0.13.13 release notes for fixes. Ruled out astral-sh/uv#15741 (ignoring user indexes when locking), astral-sh/uv#14796 (ordinary default precedence and `uv add` rewriting project settings), astral-sh/uv#19625 (ordinary mirror overrides during frozen sync), and astral-sh/uv#23412 (resolving on one index while downloading from another) as matches for the reported collision.
