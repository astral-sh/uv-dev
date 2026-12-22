# in corporate environment `uv audit` requires explicit proxy configuration while `uv add` does not

Issue: astral-sh/uv#23773

Classification: enhancement

## Summary

In uv 0.13.15 on Windows 11, `uv add` reaches the internal PyPI mirror without proxy environment variables, but `uv audit` fails to connect to `api.osv.dev/v1/querybatch`. Setting `HTTPS_PROXY` gets as far as TLS, where the reporter sees `UnknownIssuer` until enabling `UV_SYSTEM_CERTS`. The reporter also needs `NO_PROXY` to keep the internal mirror off the explicit proxy; `HTTP_PROXY` was not needed in their tests.

By default `uv audit` queries the public OSV API while the reported `uv add` uses an internal mirror. The closest reports concern OSV certificate trust and Windows system proxies; the prior static-proxy fix and explicit-proxy configuration do not add PAC support.

## Status in uv 0.14

As the maintainer noted, uv 0.14.0 uses the system CA store by default on Windows and macOS. If the corporate CA is trusted by Windows and no override selects a different CA store, `UV_SYSTEM_CERTS=true` or `system-certs = true` is no longer needed. The deprecated `native-tls` option was removed in 0.14.0.

This changes TLS trust, not routing. The release does not add PAC evaluation, so an explicit HTTPS proxy and mirror bypass may still be needed. The reporter has not confirmed behavior on 0.14.

## Draft response for uv 0.13.15

`uv add` reaching your internal mirror doesn't show that Windows is supplying a proxy for `api.osv.dev`. `uv audit` uses the same proxy and certificate settings, but it queries OSV separately. uv 0.13.15 can read a manually configured Windows proxy, but it doesn't evaluate proxy auto-configuration (PAC) scripts. To avoid setting variables in every PowerShell session, put `https-proxy`, `no-proxy` (including your internal mirror), and `system-certs = true` in your user-level `uv.toml`. That keeps the mirror off the proxy and lets uv trust your organization's CA if it's in the Windows trust store.

## Classification

The requested capability is automatic routing through Windows PAC. In uv 0.13.15 both commands inherit the same proxy and certificate settings, but they contact different hosts, and the Windows system-proxy backend reads static settings without evaluating PAC scripts. The report does not establish ignored settings, an audit-specific defect, or a regression of the earlier static-proxy fix. The observed routing and TLS failures are consistent with the missing PAC capability and use of bundled roots by default, respectively; the corporate network itself was not reproduced.

The maintainer considers the separation intentional: package-index settings do not control OSV requests, and standard proxy environment variables are the supported way to route those requests through a corporate proxy. Treating configured package indexes as implicit `NO_PROXY` entries was raised as a possible improvement, not adopted. A configured private index may be hosted externally and reachable only through the outbound proxy; automatically bypassing the proxy would make that index unreachable. The proposal concerns index bypass, not proxy discovery for OSV. The issue remains open.

## Related

- astral-sh/uv#19876 (closed) — The malware check also failed with `UnknownIssuer` at the OSV batch endpoint behind a TLS-inspecting proxy. In that report the system or custom CA settings were already supplied, and the issue closed without establishing that the OSV client ignored them. Here, enabling system trust resolves the reported TLS failure.
- astral-sh/uv#16360 (closed) — The reporter's lead describes corporate Windows timeouts with PAC and an internal mirror. Its discussion closed after the reporter verified the TLS changes in uv 0.11.0; it did not establish PAC support or track OSV egress.
- astral-sh/uv#15203 (closed) — A historical Windows regression stopped uv from honoring an existing system proxy for package downloads. That fix shipped well before uv 0.13.15, and the new report does not show a manually configured Windows proxy being ignored for the same destination.
- astral-sh/uv#15221 (merged) — Restored system-proxy discovery on Windows and macOS for the regression in astral-sh/uv#15203. This is the relevant history for static proxy settings, not a fix for PAC script evaluation.
- astral-sh/uv#16918 (merged) — Added `http-proxy`, `https-proxy`, and `no-proxy` to uv configuration. This provides a persistent workaround but is not automatic discovery or PAC support.
- astral-sh/uv#23655 (merged) — Shipped system CA trust by default on Windows and macOS in uv 0.14.0. This addresses the separate certificate-trust step, not proxy discovery or bypass.

## Internal OSV workaround

If the organization runs a reachable internal service that implements the OSV API, uv 0.13.15 supports `uv audit --service-url <internal-osv-base-url>`. This redirects vulnerability lookups so the audit need not contact the public OSV endpoint. It does not change registry project-status requests or their proxy and trust requirements. This option is verified in the release source; the reporter has not confirmed that an internal OSV service is available.

## Supporting evidence

- `crates/uv/src/lib.rs` passes the shared `BaseClientBuilder` to both commands. `crates/uv-audit-operations/src/lib.rs` builds both the advisory and registry clients from it and runs the OSV and registry project-status lookups concurrently. `crates/uv-audit/src/service/osv.rs` calls `/v1/querybatch` on the configured service, which defaults to `api.osv.dev`.
- The uv 0.13.15 and 0.14.0 release lockfiles pin reqwest 0.13.5 and hyper-util 0.1.21. uv enables reqwest's `system-proxy` feature. The Windows implementation in hyper-util's `src/client/proxy/matcher.rs` reads `ProxyEnable`, `ProxyServer`, and `ProxyOverride`; it does not evaluate PAC or perform WPAD discovery.
- `crates/uv-client/src/base_client.rs` configures proxy routing separately from certificate trust. The uv 0.14.0 release notes in `CHANGELOG.md` document the platform-specific default change and removal of `native-tls`; `docs/concepts/authentication/certificates.md` documents the current CA-store settings.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with authenticated `gh`: literal audit and OSV endpoint errors, `UnknownIssuer`, `UV_SYSTEM_CERTS`, `HTTPS_PROXY`, `NO_PROXY`, and the reported version; conceptual Windows system proxy, PAC/WPAD, corporate TLS, and proxy-bypass searches; and fix-oriented searches for OSV, proxy and reqwest changes. Followed linked discussions and checked release history. astral-sh/uv#23537 is about whether `uv run` should stop after a malware lookup fails, and astral-sh/uv#11640 concerns static Windows proxy exceptions rather than PAC.
