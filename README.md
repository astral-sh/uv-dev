# Yanked exact pin under inactive marker/extra/group leaks onto active non-pinned resolution

Issue: astral-sh/uv#23727

Classification: bug

## Summary

On a fresh `uv sync`, a Windows-only exact pin to yanked `pkg-c==2.0.0` affects a Darwin-only `pkg-c>=1.0.0` requirement: uv installs 2.0.0 for Darwin even though non-yanked 1.0.0 satisfies the active requirement. The reporter observed this on Darwin 27.2.0 arm64 with CPython 3.12.15 and uv 0.13.5 and 0.13.14. The platform-marker behavior reproduces from a fresh lock on Linux with a Darwin target and with an equivalent native Linux fixture.

The report also mentions an unselected extra, an excluded dependency group, and an unrelated workspace member, but supplies a concrete manifest only for the platform-marker case.

## Classification

This is a candidate-selection correctness bug for the disjoint platform requirements. It is reasonable for the universal lockfile to record the yanked release for the Windows pin; the unexpected result is installing it for the Darwin range despite an eligible non-yanked release. The narrower `uv pip compile` fix in astral-sh/uv#23394 shipped in 0.13.10 on November 24, 2026. It addresses a preference from an existing output file, not an ordinary project requirement in a fresh lock. The behavior reproduces before and after that fix; there is no known-good version in this report.

## Reproduction

**Outcome: reproducible.** Tested on Linux x86_64 with CPython 3.12.3, using the installed uv 0.13.12 and official Linux release binaries for uv 0.13.5 and 0.13.14. No native macOS run was performed.

In a temporary directory, serve a local HTTP Simple API at `/simple/pkg-c/` linking to `pkg_c-1.0.0-py3-none-any.whl` and `pkg_c-2.0.0-py3-none-any.whl`, with SHA-256 link fragments and `data-yanked="broken"` only on the 2.0.0 link. Both wheels are pure Python. With no `uv.lock` or `.venv`, use this `pyproject.toml` (substitute the server port):

```toml
[project]
name = "app"
version = "0.1.0"
requires-python = ">=3.12"
dependencies = [
    "pkg-c>=1.0.0; sys_platform == 'darwin'",
    "pkg-c==2.0.0; sys_platform == 'win32'",
]

[tool.uv]
index-url = "http://127.0.0.1:8000/simple/"
```

```sh
uv sync --no-cache --no-install-project --no-python-downloads \
  --python /usr/bin/python3.12 --python-platform aarch64-apple-darwin
.venv/bin/python -c 'from importlib.metadata import version; print(version("pkg-c"))'
```

All three uv versions warned that `pkg-c==2.0.0` was yanked, locked only that version of `pkg-c` behind `darwin or win32`, and printed `2.0.0` from the new environment. These fresh-lock controls gave the same results on all three versions:

| Variant | Installed `pkg-c` |
| --- | --- |
| Delete the Windows pin; still target Darwin | 1.0.0, no yank warning |
| Keep the pin; target `x86_64-pc-windows-msvc` | 2.0.0, as explicitly requested |
| Change the range marker from `darwin` to `linux`; omit `--python-platform` | 2.0.0, reproducing on the native host |
| Keep both requirements; add `environments = ["sys_platform == 'darwin'"]` under `[tool.uv]` | 2.0.0, even though the lock records Darwin as its only supported platform |

**Nearby coverage:** `universal_inactive_yanked_preference` in `crates/uv/tests/pip_compile/pip_compile.rs:4048` seeds an existing output pin with a marker requiring both Linux and Windows, then asserts `uv pip compile --universal` selects the non-yanked version. `lock_project_with_scoped_override_yank` in `crates/uv/tests/lock/lock.rs:4713` asserts that a scoped override allows a yanked release. Neither covers a fresh project sync with an ordinary exact pin restricted to a different platform.

The extra, group, and workspace variants are unverified without their manifests and selection flags. Not selecting a scope for installation does not necessarily make its constraints mutually exclusive at lock time: jointly installable scopes can require a single shared version. Check those cases separately from the disjoint platform reproduction.

## Implementation Notes

The checkout constructs a universal resolver environment for a fresh project lock (`crates/uv-lock-operations/src/lock.rs:973`) and initializes the provider with one `AllowedYanks` policy (`crates/uv-resolver/src/resolver/mod.rs:210`). That policy stores exact pins by package and version, without their originating scope (`crates/uv-resolver/src/yanks.rs:27`), and wheel eligibility checks that key (`crates/uv-resolver/src/version_map.rs:892`). This is consistent with the observed effect of the inactive pin; no instrumented run or fix was tested. A regression test should verify that a fresh lock installs 1.0.0 for the unpinned branch and 2.0.0 for the pinned branch.

## Related

- astral-sh/uv#23394 (merged PR) — Filters existing output-file preferences whose markers can never match in `uv pip compile --universal`, preventing such a preference from allowing a yank. The report instead concerns a fresh project lock and an input pin that is valid in one platform branch but not another.
- astral-sh/uv#23728 (open issue) — Companion report about a pin in an unrelated member, extra, or group affecting the version installed for an active member. It concerns prerelease admission and stable-first fallback, not the registry yank exception, and reports correct behavior for its standalone platform split.
- astral-sh/uv#19970 (merged PR) — Documents that explicitly scoped dependency overrides grant yank permission across the resolution even when their override scope is not selected. This is relevant to the shared candidate-policy design, but the reported manifest uses ordinary dependencies, not scoped overrides.
- astral-sh/uv#23637 (merged PR) — Prevents an explicit index from a dependency group from affecting a base dependency when its marker cannot match the project’s supported Python range. An analogous policy-scope problem, but the fix applies to index routing, not yanked version eligibility.

Prior triage found no duplicate. It also distinguished astral-sh/uv#21430, astral-sh/uv#21435, and astral-sh/uv#23551 (recording yanked files for an already selected version), astral-sh/uv#19112 (installing from an existing lock after a yank), and astral-sh/uv#11104 (omitting groups from locking entirely).
