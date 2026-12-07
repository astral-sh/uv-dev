# Managed Python installs silently broken: pinned install_only_stripped artifacts (20261013) lack C extensions

Issue: astral-sh/uv#23582

Classification: question

## Summary

On Arch Linux with uv 0.13.13, the reporter attributes Blender 5.3 startup errors (`ModuleNotFoundError` for `math` or `_posixsubprocess`) and allegedly broken managed-Python venvs to the CPython 3.14.8 x86_64 GNU/Linux archive. They report the same `lib-dynload` layout after reinstalling and across multiple patch versions. The two-file shared-module layout is confirmed, but the named extensions are built into `libpython`; they work in the exact archive, in a clean managed install, and in a venv. Blender was not tested, so its startup error remains unexplained.

## Classification

No uv correctness bug or regression is confirmed. The count of shared objects in `lib-dynload` is not a count of available C extensions, so an install-time check based on that count would reject a working build. Switching archive flavors would not change the observed layout. The download code in `crates/uv-python-managed/src/downloads.rs` checks the archive hash during extraction; that verifies the artifact's identity, not which runtime a separate application initializes.

On December 7, 2026, upstream confirmed that statically linking native standard-library extensions into the interpreter and `libpython` is intentional and closed the archive report. A uv maintainer cited that explanation, and the uv issue was closed as not planned. Neither closure identifies what caused the reported Blender startup failure.

## Reproduction

**Outcome: `not_reproducible`.** The layout is reproducible; the claimed missing imports are not. Tested on Ubuntu 24.04.5 LTS, x86_64 GNU/Linux (glibc 2.39), rather than the reporter's Arch Linux system. Used the published uv 0.13.13 binary and the installed uv 0.13.12 binary on `PATH`, with separate managed-install directories and caches. All test state was under a temporary directory, with no inherited Python or uv configuration.

Minimal probe in a clean shell with uv 0.13.13 on `PATH`:

```sh
work=$(mktemp -d /tmp/uv-23582.XXXXXXXX)
cd "$work"
export HOME="$work/home" XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
export TMPDIR="$work/tmp" UV_CACHE_DIR="$work/cache" UV_PYTHON_INSTALL_DIR="$work/python"
export UV_PYTHON_BIN_DIR="$work/bin" UV_NO_MODIFY_PATH=1
mkdir -p "$HOME" "$TMPDIR" "$UV_PYTHON_BIN_DIR"
export PATH="$UV_PYTHON_BIN_DIR:$PATH"
uv --no-config python install 3.14.8
uv --no-config venv --managed-python --python 3.14.8 venv
probe='import sys, math, socket, ssl, _socket, _ssl, _posixsubprocess; print(sys.executable, sys.base_prefix); print([(m.__name__, m.__spec__.origin) for m in (math, _socket, _ssl, _posixsubprocess)])'
"$(uv --no-config python find --managed-python 3.14.8)" -I -c "$probe"
python3.14 -I -c "$probe"
./venv/bin/python -I -c "$probe"
```

- All three invocations imported the modules successfully; `math`, `_socket`, `_ssl`, and `_posixsubprocess` reported `built-in`. Normal startup (without `-I`) via the `PATH` executable and venv also passed a smoke check that created a socket and a default TLS context and launched a child Python process.
- `uv python install --force --reinstall 3.14.8` left the venv working. A fresh 3.14.10 install (build `20261201`) passed the import probe. So did a 3.14.8 venv installed and created with uv 0.13.12; both uv release catalogs select the same `20261013` artifact for 3.14.8.
- The exact `install_only_stripped` archive's SHA-256 matched the uv catalog and upstream release digest (`d8faa1b588506b9e3e5a3f57807bb056d534a1641a6b10d15b6ea3f0b413b960`). The executable and `libpython3.14.so.1.0` from both uv installs matched the extracted archive byte for byte. The stripped and non-stripped archives each contain only `_dbm` and `_tkinter` shared modules in `lib-dynload`. The stripped archive's `libpython` exports the tested built-ins' initializer symbols, and its directly extracted interpreter imports them.
- Existing coverage is partial. `crates/uv/tests/python/python_install.rs` (`python_install`) runs the bin-linked managed CPython 3.15 and asserts that `import subprocess` works; it also checks reinstall success. `crates/uv/tests/python/venv.rs` (`venv_python_preference`) checks managed interpreter selection for venv creation. Neither exercises this exact 3.14.8 artifact's imports from a venv. No exact-match test was found under `crates/uv/tests/` or `crates/uv-client/tests/it/`.

To investigate the remaining Arch/Blender report, ask for the output from the direct managed-Python probe above on the affected machine, the exact Blender build and launcher, the Python home and `libpython` that Blender actually loads, and any `PYTHONHOME`/`PYTHONPATH` overrides. If a venv fails outside Blender, ask for the exact creation command, the interpreter path, and the full import error.

## Related

- astral-sh/python-build-standalone#1483 (closed): Reports the same build, flavor, checksum, and two-file `lib-dynload` layout. Upstream confirmed that the extensions are linked in rather than missing, consistent with the successful imports from the verified archive.
- astral-sh/python-build-standalone#1467 (open): Proposes building most standard-library extensions as shared modules by default on Linux and macOS. This would change the archive layout for future builds; it is not a fix for missing extensions in `20261013`.
- astral-sh/uv#22788 (merged): Restored `20261013` for the exact CPython 3.14.8 x86_64 GNU/Linux pin after an intermittent `SIGBUS` in CodSpeed profiling with `20261020`. Explains the older pin, but the crash is not the reported import failure.
- astral-sh/uv#22527 (merged): Synced the `20261013` upstream release into uv on October 14, 2026, including the managed download in question. This is the pin's origin, not an import fix.
- astral-sh/uv#23494 (merged): Synced `20261201`, which uv 0.13.13 selects for the reported 3.11.18, 3.12.16, 3.13.18, and 3.14.10 GNU/Linux x86_64 pins. The report spans multiple build dates, not just `20261013`; 3.14.10 also passed the import probe.

## Search scope

Prior triage searched uv and upstream issue and PR history for the build date, archive flavors, extension import errors, embedded Python and venv discovery, and download validation. No matching uv fix or duplicate surfaced. Ruled out astral-sh/uv#16455 (similar import errors during builds through nested symlinks), astral-sh/uv#19393 (uv substitutes an explicitly selected embedded executable), astral-sh/uv#12173 and astral-sh/python-build-standalone#380 (stdlib `venv` with a symlink-derived Python home, addressed upstream by astral-sh/python-build-standalone#896 for 3.14+), and astral-sh/uv#23529 (package archive hash refactor, not managed Python install validation). The flavor selection in astral-sh/uv#5451 is historical context, not a fix for missing imports.
