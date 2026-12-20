# [Bug] 配置文件 uv.toml 中 `python-install-mirror` 写在 `[[index]]` 之后时被解析为 None（单个 index 也会复现）

Issue astral-sh/uv#24133

Classification `bug`

## Summary

The reporter uses uv 0.14.0 on Windows 11 x86-64. When `python-install-mirror` follows a `[[index]]` header in `uv.toml`, `uv python install 3.11 --show-settings` displays `python_install_mirror: None` and the reporter sees the built-in Astral download origin. One index is enough. Moving the key above the header produces `Some(...)`. The reporter also describes an npmmirror URL that issues a 302 to its CDN and asks whether the two observations are connected.

No duplicate surfaced. The closest work added unknown-setting warnings outside `[[index]]`, established root-level mirror configuration, and introduced the default Astral download URL. uv 0.14.0 reproduced the silent drop on Linux. A local HTTP 302 check succeeded. The reported npmmirror behavior on Windows remains unverified.

## Draft response

在 TOML 中，`[[index]]` 后面的键属于当前索引条目。请把 `python-install-mirror` 放在文件的第一个表头之前，再运行 `uv python install 3.11 --show-settings`，确认它显示为 `Some(...)`。我用 uv 0.14.0 和一个 `[[index]]` 复现了这个现象。这里缺少一条诊断。uv 应该提示这个键放错了位置。

在本地测试中，uv 0.14.0 收到 HTTP 302 后访问了重定向目标。显式配置的 CPython 镜像是 uv 为该下载选择的唯一来源。若 `--show-settings` 已显示 npmmirror 地址，但你仍看到 `releases.astral.sh`，请贴出同一配置下 `uv python install 3.11 -v` 的首次下载 URL 和后续错误或重定向信息，省略敏感信息。

## Classification

uv 0.14.0 silently accepts `python-install-mirror` as an unknown field under `[[index]]`. TOML assigns the key to the current index entry, so `None` is correct for the unset root option. The bug is the missing diagnostic for the misplaced key. The prior warning work covered other scopes, and no existing issue or pull request was found that tracks this case.

## Related

- astral-sh/uv#23446 (merged) — Warn and skip unknown settings in uv configuration files. Introduced warnings for unknown root settings and keys in the `pip` and `audit` tables before 0.14.0. Its collector leaves unknown keys in `[[index]]` entries unreported.
- astral-sh/uv#23451 (open) — Add `UV_STRICT_CONFIG` to reject unknown settings. Proposes promoting the existing unknown-setting warnings to errors. Its patch reuses the same collector, so the misplaced mirror key would still go undetected.
- astral-sh/uv#8186 (closed) — Make UV_PYTHON_INSTALL_MIRROR configurable in uv.toml. Requested persistent CPython and PyPy mirror configuration, which shipped in astral-sh/uv#8695. The request concerned support for the setting itself.
- astral-sh/uv#8695 (merged) — Make Python and PyPy install mirrors configurable in uv.toml. Added `python-install-mirror` as a root `uv.toml` setting and wired it into `uv python install`. This establishes where the supported key takes effect.
- astral-sh/uv#18207 (merged) — Fetch CPython from an Astral mirror by default. Made `releases.astral.sh` the first built-in CPython download source when no user mirror is effective. This explains the observed default URL when the setting is `None`.

## Supporting evidence

- The Linux x86-64 release of uv 0.14.0 exited successfully with empty stderr for both placements using `uv --config-file <file> --offline python install 3.11 --show-settings` with an isolated environment. With the mirror line below the header it printed `None`. With the same line above the header it printed `Some("https://example.org/python")`. A separate root-level `python-install-miror` typo triggered an unknown-setting warning.
- Python's `tomllib` parsed the first file with the mirror key in `index[0]` and the second with the key at the root. The TOML array-of-tables rules assign the bare key to the current element. [TOML array-of-tables specification](https://toml.io/en/v1.0.0#array-of-tables)
- In the checkout, `IndexWire` in `crates/uv-distribution-types/src/index.rs` has no mirror field. `ParsedOptions::collect_unknown` in `crates/uv-settings/src/lib.rs` reports unknown keys at the root and in `pip` and `audit`. It skips paths through index array entries. [uv configuration files](https://docs.astral.sh/uv/concepts/configuration-files/#settings)
- `download_urls_with_astral_mirror` in `crates/uv-python-managed/src/downloads.rs` returns only the rewritten download URL when a CPython mirror is configured. A local test on the 0.14.0 release followed a 302 to a second loopback HTTP origin and reported the destination's 404. The reporter's actual npmmirror request and the Windows binary were unverified.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests in astral-sh/uv. Literal queries covered `python-install-mirror`, `python_install_mirror`, `None`, `--show-settings`, `uv.toml`, index placement, `npmmirror.com`, and `releases.astral.sh`. Conceptual searches covered arrays of tables, silently ignored configuration, unknown fields and strict parsing, and CPython redirect and fallback behavior without the specific host, platform, or version. GitHub keyword search missed known pull requests and rate-limited some queries. Reviewed 1,300 recent pull request titles across all three states, configuration and download history, and linked fixes and comments. Ruled out astral-sh/uv#10192 because it used an array-of-tables header for the mirror key itself, astral-sh/uv#16671 because only URL display was wrong and installation used the mirror, and astral-sh/uv#22951 because it requests stricter handling of an existing warning. The redirect in astral-sh/uv#24008 concerns rewriting package URLs in redirected PyPI Simple API responses, and astral-sh/uv#23975 concerns an interrupted download from the built-in Astral mirror.
