# [Bug] 配置文件 uv.toml 中 `python-install-mirror` 写在 `[[index]]` 之后时被解析为 None（单个 index 也会复现）

Issue astral-sh/uv#24133

Classification `bug`

## Summary

The reporter used uv 0.14.0 (5fa93ac02) on Windows 11 x86-64 and supplied no installed Python version. When `python-install-mirror` follows a `[[index]]` header in `uv.toml`, `uv python install 3.11 --show-settings` reports `python_install_mirror: None`. The reporter saw the built-in Astral download origin and initially expected the mirror setting to take effect in either position. Moving the mirror key above the first table header enables it. The reporter now asks for a warning about the misplaced key, since the silent fallback made the mirror look broken. The report separately describes an npmmirror CDN redirect and apparent fallback to the Astral download origin.

## Classification

TOML assigns keys below `[[index]]` to the current index entry, so the root `python-install-mirror` setting is unset. The issue is the missing diagnostic for the unexpected key inside the index entry. `IndexWire` in `crates/uv-distribution-types/src/index.rs` has no mirror field. Serde reports that it ignored the key, but before the fix `ParsedOptions::collect_unknown` in `crates/uv-settings/src/lib.rs` recognized unknown keys only at the root and in the `pip` and `audit` tables. The misplaced index key produced no warning in either tested uv version. [TOML array-of-tables specification](https://toml.io/en/v1.0.0#array-of-tables)

## Reproduction

**Reproducible.** Tested on Linux x86-64 with the installed uv 0.13.12 and separately with the published uv 0.14.0 Linux executable from PyPI. Python 3.12.3 ran the test harness and its `tomllib` check. uv was asked for managed CPython 3.11. The settings check used an isolated environment, home, and cache under `$TMPDIR`, with no mirror environment override and no downloads.

In a fresh temporary directory, create this `uv.toml` and run the settings command from that directory.

```toml
[[index]]
name = "pypi"
url = "https://pypi.org/simple/"
python-install-mirror = "https://example.org/python"
```

```sh
uv --offline python install 3.11 --show-settings
```

Both versions exited 0 with empty stderr and displayed `python_install_mirror: None`. Moving just the mirror line above `[[index]]` displayed `Some("https://example.org/python")`, again with exit 0 and empty stderr. Two index entries with the mirror below the second header also gave `None` without a warning. Python's `tomllib` put the key inside the index entry in the failing layouts and at the root in the working layout. As a diagnostic control, uv 0.14.0 warned about a root-level `python-install-miror` typo.

On uv 0.13.12, `uv --offline python list cpython@3.11 --only-downloads --show-urls` displayed a CPython URL on `releases.astral.sh` with the key below the header and a URL on `example.org` with it above the header.

For the separate redirect observation, uv 0.14.0 ran `uv python install 3.11 -v` with a root-level mirror pointing to a loopback HTTP server. The server returned 302 to a second loopback origin, which uv requested. uv reported that origin's deliberate 404 and made no observed request to `releases.astral.sh`. The actual npmmirror endpoint and Windows run remain unverified. If the reporter still sees the Astral URL with `Some(...)` for the npmmirror setting, the useful follow-up is the initial download URL and subsequent redirect or error from the same `-v` run, with sensitive URL details omitted.

The existing `unknown_uv_toml_settings` test in `crates/uv/tests/sync/show_settings.rs` asserts warnings for unknown root, `pip`, and `audit` settings. The `python_list_with_mirrors` test in `crates/uv/tests/python/python_list.rs` asserts the default CPython URL and that a root-level configured mirror changes it. Neither test exercises a mirror key inside `[[index]]`.

## Fix

uv now collects unknown keys directly inside each configured index entry and includes the zero-based entry number in the existing warning. The warning identifies `index[0].python-install-mirror` in `uv.toml` and `tool.uv.index[0].python-install-mirror` in `pyproject.toml`. The root mirror remains unset in both fixtures because the key belongs to the index entry.

The parent regressions passed before the change while asserting silent success. Adding the warning expectations made both fail before the production change. Both now pass in the debug profile alongside `unknown_uv_toml_settings`, `unknown_pyproject_setting`, `resolve_config_file`, `index_priority`, and `python_list_with_mirrors`. An offline two-entry check identified the misplaced key as `index[1].python-install-mirror`. In an offline round trip, `uv --offline add --frozen --python /usr/bin/python3 --index internal=https://example.org/simple iniconfig` wrote the project index, and `uv --offline python install 3.11 --show-settings` read the root mirror from the resulting file without warnings.

## Related

- astral-sh/uv-dev#3765 added the parent regression tests for the misplaced mirror in both configuration files.
- astral-sh/uv#23446 (merged) added warnings for unknown root, `pip`, and `audit` settings before 0.14.0. Its collector leaves unknown keys in `[[index]]` entries unreported.
- astral-sh/uv#23451 (open) proposes `UV_STRICT_CONFIG` to promote unknown-setting warnings to errors. The reviewed patch uses the same collector.
- astral-sh/uv#8186 (closed) requested persistent CPython and PyPy mirror configuration.
- astral-sh/uv#8695 (merged) added root-level mirror settings to `uv.toml` and wired them into `uv python install`.
- astral-sh/uv#18207 (merged) made `releases.astral.sh` the first built-in CPython download source when no user mirror is effective.

## Search scope

The prior issue and pull request search found no duplicate for the missing diagnostic. It covered configuration parsing and Python mirror redirects, with keyword search supplemented by a review of recent pull request titles and configuration and download history. astral-sh/uv#10192 concerns using an array-of-tables header for the mirror key itself. astral-sh/uv#16671 concerns URL display while installation used the configured mirror. astral-sh/uv#22951 concerns stricter handling of an existing warning. astral-sh/uv#24008 concerns package URL rewriting after a PyPI Simple API redirect. astral-sh/uv#23975 concerns an interrupted download from the built-in Astral mirror.

Pull request: https://github.com/astral-sh/uv-dev/pull/3766
