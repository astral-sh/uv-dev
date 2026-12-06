# Managed Python installs silently broken: pinned install_only_stripped artifacts (20261013) lack C extensions

Issue: astral-sh/uv#23582

Classification: question

## Summary

On Arch Linux with uv 0.13.13, the reporter attributes Blender startup errors and broken managed-Python virtual environments to missing standard-library extensions in the CPython 3.14.8 x86_64 GNU/Linux archive. They report the same layout after reinstalling and across several patch versions. They propose changing the build pin or archive flavor and adding an install-time check. The archive layout is real, but the tested extensions are built in and both the exact artifact and a freshly installed managed interpreter and venv import them successfully. The Blender failure remains unexplained.

## Draft response

The archive you identified does contain only two shared modules in `lib-dynload`, but `math`, `_socket`, `_ssl`, and `_posixsubprocess` are compiled into `libpython`. I verified the published checksum and reproduced successful imports in both a fresh uv 0.13.13 managed install of 3.14.8 and a venv created from it. The non-stripped archive has the same two files in `lib-dynload`, so switching flavors would not change that layout.

Could you run `"$(uv python find --managed-python 3.14.8)" -I -c 'import sys; print(sys.executable, sys.base_prefix); import math, socket, ssl, _posixsubprocess'` on the affected machine and share the output? If that passes but Blender still fails, please share the Python home and `libpython` Blender actually selects. If a uv-created venv also fails outside Blender, please include the exact command used to create it and its import error.

## Classification

The evidence contradicts the proposed missing-extension defect: the named modules work in the exact archive, via a clean `uv python install`, and in a venv. The reported Blender failure and any machine-specific venv failure still need interpreter-selection details before they can be attributed to uv. There is no confirmed uv correctness bug or regression, and the upstream report repeats the archive inference rather than establishing the Blender failure. A post-extraction check based on the number of shared objects in `lib-dynload` would reject the verified working build.

## Related

- astral-sh/python-build-standalone#1483 (open): Reports the same build, flavor, checksum, and two-file `lib-dynload` layout. It is the upstream counterpart to the archive claim; the verified artifact imports the cited extensions as built-ins, so the listing does not establish a packaging defect.
- astral-sh/uv#22788 (merged): Restored `20261013` for the exact CPython 3.14.8 x86_64 GNU/Linux pin after an intermittent `SIGBUS` in CodSpeed profiling with `20261020`. Explains the older pin, but the crash is not the reported import failure.
- astral-sh/uv#22527 (merged): Synced the `20261013` upstream release into uv on October 14, 2026, including the managed download in question. This is the pin's origin, not an import fix.
- astral-sh/uv#23494 (merged): Synced `20261201`, which uv 0.13.13 selects for the reported 3.11.18, 3.12.16, 3.13.18, and 3.14.10 GNU/Linux x86_64 pins. The report spans multiple build dates, not just `20261013`; 3.14.10 also passed the import probe.

## Supporting evidence

- The download catalog at the uv 0.13.13 release tag matches the checkout's `crates/uv-python-managed/download-metadata.json`. The 3.14.8 asset's SHA-256 matches the catalog and GitHub release metadata (`d8faa1b588506b9e3e5a3f57807bb056d534a1641a6b10d15b6ea3f0b413b960`). For the reported GNU/Linux x86_64 target, 3.14.6 and 3.14.7 are also pinned to distinct dates (`20260804` and `20260929`).
- Both checksum-verified 3.14.8 archive flavors list only `_dbm` and `_tkinter` as shared modules in `lib-dynload`. The stripped archive's `libpython3.14.so.1.0` exports the initializer symbols for `math`, `_socket`, `_ssl`, `_posixsubprocess`, `_json`, and `_sqlite3`. The extracted interpreter imports them and gives `built-in` as their module origin.
- In a clean x86_64 GNU/Linux environment using the published uv 0.13.13 binary, `uv python install 3.14.8 --no-bin` and `uv venv --managed-python --python 3.14.8` succeeded. The installed Python executable and `libpython` were byte-identical to the verified archive copies. Both the managed interpreter and venv imported `math`, `socket`, `ssl`, and `_posixsubprocess`. A clean 3.14.10 install passed the same probe. Blender and the reporter's machine were not tested.
- The managed download code in `crates/uv-python-managed/src/downloads.rs` verifies the archive hash and extracts and persists it without an import probe at that stage. That check establishes that the bytes match the pin, not that a separate embedding application loads the same runtime.

## Search scope

Searched open and closed uv issues and open, closed, and merged PRs with authenticated `gh`, using the build date, archive flavors, `lib-dynload`, module names and import errors, and separate queries for missing stdlib modules, embedded Python and venv discovery, checksum versus runtime validation, import smoke tests, repins, and rollbacks. Checked the 0.13.13 catalog history and followed upstream and cross-referenced issue/PR chains. No matching uv fix or duplicate surfaced. Ruled out astral-sh/uv#16455 (similar import errors during builds through nested symlinks), astral-sh/uv#19393 (uv substitutes an explicitly selected embedded executable), astral-sh/uv#12173 and astral-sh/python-build-standalone#380 (stdlib `venv` with a symlink-derived Python home, addressed upstream by astral-sh/python-build-standalone#896 for 3.14+), and astral-sh/uv#23529 (package archive hash refactor, not managed Python install validation). The flavor selection in astral-sh/uv#5451 is historical context, not a fix for missing imports.
