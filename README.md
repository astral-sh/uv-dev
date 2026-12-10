# Proxy index '...' cannot use the same URL as ordinary index '...': how do I properly setup the proxy feature for an open-source project?

Issue: astral-sh/uv#23677

Classification: question

## Summary

On uv 0.13.13, `uv lock` rejects an Artifactory Simple API URL configured both as an ordinary index and as a proxy. The reporter wants company developers to use Artifactory for public projects without putting company URLs in shared lockfiles, while still requiring Artifactory for internal projects. The release supports a locally scoped PyPI proxy and an opt-in migration for a bare default URL. Artifactory's artifact path layout is a separate portability concern.

## Draft response

That error means uv still sees the Artifactory URL as an ordinary index as well as a proxy. Adding a PyPI default doesn't remove a separate ordinary index declaration, and environment settings take precedence over project config. A one-off `uvx --index` doesn't set a global default for `uv lock`; check your user/system `uv.toml` and shell settings such as `UV_INDEX` and `UV_DEFAULT_INDEX`.

For public repos, leave PyPI as the default and keep the proxy out of the shared project config. Remove the ordinary Artifactory entry from the configuration used for those repos, then set these in your company shell or CI job for public repos:

```sh
export UV_PROXY_INDEX=mirror=https://proxy.example.com/simple/
export UV_PROXY_INDEX_MIRROR_PROXY_FOR=https://pypi.org/simple/
export UV_PROXY_INDEX_MIRROR_ARTIFACT_BASE_URL=https://proxy.example.com/files/
```

Replace the example URLs with your mirror's endpoints. You don't need a `UV_INDEX` entry or an explicit PyPI artifact base; the docs' `private` example is for proxying a separate, non-PyPI upstream. If your existing `UV_DEFAULT_INDEX` is just the mirror URL, 0.13.13 lets you keep it in the public setup with `UV_DEFAULT_INDEX_IS_PROXY=1` (astral-sh/uv#23490). That doesn't convert an extra index from `UV_INDEX`.

For internal repos, keep Artifactory as an ordinary default (`[[tool.uv.index]]` with `default = true`, or `UV_DEFAULT_INDEX` in a shared internal shell or CI profile), without the public PyPI proxy settings. A shared internal profile means you don't have to edit each repo.

One caveat: the proxy must preserve the artifact path after the base URL. If your Artifactory serves files under package/version paths instead of PyPI's hashed paths, changing the base URL won't make the lockfile portable; that case is tracked in astral-sh/uv#23275. Before committing a lock generated through the proxy, verify `uv sync --frozen` without the proxy in a fresh environment with an empty cache.

## Classification

The report asks how to scope an existing feature. uv deliberately rejects a URL declared in both roles, and the reported version already provides both local PyPI proxy configuration and the opt-in conversion for bare defaults. A project default changes index selection; it does not remove ordinary declarations from the merged index list. The reporter hasn't identified where the old declaration comes from, so it isn't known whether the bare-default migration applies. The separate Artifactory path limitation may affect the recommended setup, but the reported failure occurs during configuration validation, not artifact mapping. No incorrect behavior, regression, or duplicate of the setup question was established.

## Related

- astral-sh/uv#23490 (merged) — Allow a proxy URL as the default index. This is the closest setup match: `UV_DEFAULT_INDEX_IS_PROXY=1` lets 0.13.13 keep a bare mirror default while recording the upstream URLs. It does not convert an ordinary extra index.
- astral-sh/uv#23449 (merged) — Allow `proxy-for` to select an upstream index by URL. A local proxy can target implicit PyPI directly without an ordinary PyPI declaration; a replacement default can leave the URL target unavailable.
- astral-sh/uv#23463 (merged) — Allow configuring proxy indexes with environment variables. Supplies the proxy-only shell configuration for public repositories. The named non-PyPI example configures a separate upstream; it does not convert an existing ordinary mirror.
- astral-sh/uv#23275 (open) — Path-independent artifact mapping. A maintainer confirmed that Artifactory's package/version layout can defeat prefix-only mapping. It is relevant to portability after valid configuration, not to the same-URL error.
- astral-sh/uv#20790 (merged) — Support proxy indexes through reversible artifact URLs. Establishes the separate proxy and upstream roles and the canonical lockfile behavior for a shared public project.
- astral-sh/uv#6349 (closed) — Request for `uv.lock` to support different index URLs across developer machines and CI. Includes the reporter's earlier public-lockfile use case and was closed after proxy support landed, with non-reversible paths moved to astral-sh/uv#23275. It does not track the current configuration error.

## Supporting Evidence

- `CHANGELOG.md:3` and the GitHub release record place the URL target, environment configuration, and bare-default migration in 0.13.13, released December 4, 2026, before this report.
- `crates/uv-distribution-types/src/proxy_index.rs:505` checks ordinary declarations for the proxy URL; `crates/uv-distribution-types/src/index_url.rs:619` searches the ordinary index list, not just the selected default. `crates/uv/tests/it/proxy_index.rs:338` asserts the reported diagnostic.
- `docs/concepts/configuration-files.md:55` describes configuration merging and environment precedence. `docs/concepts/indexes.md:55` documents the PyPI proxy, built-in artifact base, and matching path suffix requirement. The compatibility procedure is at `docs/concepts/indexes.md:169`; `crates/uv/tests/it/proxy_index.rs:1180` covers migrating a managed default while retaining upstream URLs.

## Search Scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh` for the exact same-URL error, `proxy-index`, `proxy-for`, `UV_PROXY_INDEX`, and `UV_DEFAULT_INDEX_IS_PROXY`. Searched separately for ordinary/default index precedence, user-configured indexes, mirrors and portable lockfiles, and Artifactory artifact paths. Checked candidate discussions and their references, PR metadata, and the 0.13.13 release notes for fixes. Ruled out astral-sh/uv#15741 (ignoring user indexes when locking), astral-sh/uv#14796 (ordinary default precedence and `uv add` rewriting project settings), astral-sh/uv#19625 (ordinary mirror overrides during frozen sync), and astral-sh/uv#23412 (resolving on one index while downloading from another) as matches for the reported collision.
