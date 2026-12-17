# Support HTTP redirects of the Simple API in proxy-index

Issue astral-sh/uv#24008

Classification **enhancement**

## Summary

The report configures PyPI as the canonical index and a redirecting mirror as its `[[proxy-index]]` in `uv.toml`. When the Simple API request redirects to a regional mirror, the returned package metadata advertises an artifact URL under that mirror's host. uv rejects the URL with `does not match the artifact-base-url prefix` because the configured artifact base points to the redirect service. MirrorZ can choose different mirrors based on user location or availability.

MirrorZ independently reported the same failure and reverted its setup instructions. The original uv implementation requires a fixed artifact prefix, and the open mapping follow-up concerns registries with different artifact paths.

## Draft response

uv follows the Simple API redirect in your example. The error occurs when the selected mirror advertises an artifact URL outside your configured `artifact-base-url`, which uv uses to map the URL back to PyPI. For now, you can point both `url` and `artifact-base-url` directly at one mirror whose advertised artifact URLs match that prefix and preserve PyPI's artifact paths. This issue can track support for MirrorZ's changing mirror targets.

## Classification

uv follows the Simple API redirect, then checks the advertised artifact URL against the configured proxy prefix before mapping it back to PyPI. That fixed-prefix check is part of the original proxy-index design. Supporting a mirror selector whose artifact origin changes would extend that design. The related mapping issue covers different artifact path layouts, and no existing uv issue or pull request was found that tracks this redirect case.

## Related

- mirrorz-org/mirrorz-docs#80 (closed). Reports the same MirrorZ 302 and artifact-prefix mismatch on uv 0.13.15. The MirrorZ maintainers closed their documentation issue after reverting the proxy-index instructions.
- astral-sh/uv#20790 (merged). Introduced proxy indexes in uv 0.13.10 using a reversible swap between fixed artifact URL prefixes. That mapping accounts for the rejection when the Simple API response advertises a different mirror host.
- astral-sh/uv#23275 (open). Tracks mapping artifacts in both directions when registries such as Artifactory and Google Artifact Registry change the path suffix. MirrorZ can preserve that suffix while the Simple API redirect changes the advertised artifact host.
- astral-sh/uv#6349 (closed). The original portable-lockfile discussion includes a pre-feature workaround for MirrorZ's variable redirect target. Maintainers closed it after the fixed-prefix implementation landed and directed other use cases to separate issues.

## Supporting evidence

- `crates/uv-client/src/registry_client.rs:705` uses the final Simple API response URL as the base for relative artifact links. The reported URL is already absolute and points directly to the selected mirror.
- `crates/uv-distribution-types/src/proxy_index.rs:184` checks the URL origin and path prefix. The proxy-to-canonical rewrite at line 259 returns `UnmappedUrl` when that check fails. The resolver applies this mapping at `crates/uv-resolver/src/version_map.rs:766` while building candidates.
- `crates/uv/tests/it/proxy_index.rs:2784` covers the same diagnostic for an artifact outside the configured prefix. The 0.13.10 release notes identify the fixed-prefix implementation that introduced proxy indexes. The MirrorZ report supplies a live example on 0.13.15. This handoff relies on source inspection and the published reports.

## Search scope

Searched open and closed uv issues and open, closed, and merged pull requests for `proxy-index`, `artifact-base-url`, the prefix-mismatch error, Simple API redirects, MirrorZ and CERNET, and broader mirror, registry, and redirect terms. Followed the portable-lockfile and reversible artifact mapping discussions and checked the release notes. Supplemented empty pull request search results with an all-state pull request listing filtered for redirects, mirrors, proxy indexes, and artifact mapping. Ruled out astral-sh/uv#23677, which reports the same error for an Artifactory path mismatch, astral-sh/uv#7153, which concerns the registry recorded after an ordinary index redirects, and astral-sh/uv#23698, an unmerged cache revalidation proposal involving stale relative links. Some additional issue queries were rate-limited.
