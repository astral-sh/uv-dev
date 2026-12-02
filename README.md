# failure to inspect Python interpreter graalpy-25.0.5.1-windows-amd64

Issue: astral-sh/uv#23501

Classification: bug

## Summary

cibuildwheel reports that `uv venv <venv> --python <path-to-graalpy.exe>` fails with uv 0.13.10 and
GraalPy 25.0.5.1 on Windows Server 2025 x86_64. Instead of creating a virtual environment, uv
reports that interpreter inspection exited with code 1 after the Windows CPU probe raised
`_ctypes.ArgumentError: argument 2:` at `VirtualAlloc`. The reporter asks why the `x86_64_v2`
fallback does not apply. The same traceback reproduces with the released Windows binaries under
Wine, without cibuildwheel or a project.

## Classification

Confirmed interpreter inspection regression: uv 0.13.7 creates the venv, while uv 0.13.8 and
0.13.10 fail before venv creation with the same GraalPy executable. The failure is in the Windows
CPU probe, not wheel selection. Why the `ctypes` exception escapes the handler remains unconfirmed.
Initial triage found no earlier report or fix for this Windows failure; the earlier GraalPy fix
covers a different macOS code path.

## Reproduction

**Reproducible.** On Ubuntu 24.04 x86_64 with Wine 9.0, run the official x86_64 Windows uv binaries
against Oracle's `graalpy-25.0.5.1-windows-amd64.zip`. The interpreter starts directly and reports
Python 3.12.8, GraalVM 25.0.5.1 (amd64), and `sys.platform == "win32"`. From a fresh temporary
directory with the archives extracted as shown, run the following Windows commands (each uses a
fresh cache, with no config, project, or preview flags):

```powershell
.\uv-0.13.10-win\uv.exe --no-config --offline --cache-dir .\wine-cache-0.13.10 venv .\venv-0.13.10 --python .\graalpy-25.0.5.1-windows-amd64\bin\graalpy.exe
.\uv-0.13.8-win\uv.exe --no-config --offline --cache-dir .\wine-cache-0.13.8 venv .\venv-0.13.8 --python .\graalpy-25.0.5.1-windows-amd64\bin\graalpy.exe
.\uv-0.13.7-win\uv.exe --no-config --offline --cache-dir .\wine-cache-0.13.7 venv .\venv-0.13.7 --python .\graalpy-25.0.5.1-windows-amd64\bin\graalpy.exe
```

- **uv 0.13.10 and 0.13.8:** uv exits 2 and leaves no venv. The interpreter query exits 1 with
  `_ctypes.ArgumentError: argument 2:` at `kernel32.VirtualAlloc(None, len(code), 0x3000, 0x04)`.
  The 0.13.10 traceback matches the reported frames and line numbers.
- **uv 0.13.7:** Exits 0 and creates the venv, including `pyvenv.cfg`. Pinning to this pre-probe
  release avoids the failure under Wine; this workaround was not tested on native Windows.
- **Native Linux control:** The installed uv 0.13.9 creates a venv with the Linux GraalPy 25.0.5.1
  build. That run does not exercise the Windows CPU probe.

No existing test was found for this GraalPy Windows probe failure. `create_venv` in
`crates/uv/tests/python/venv.rs` verifies creation with CPython 3.12, and
`python_find_script_interpreter_error_chain` in `crates/uv/tests/python/python_find.rs` verifies
error reporting for a Unix shell fixture that exits 42. Neither exercises Windows `ctypes`.

## Related

- astral-sh/uv#22832 (merged), Support x86-64 microarchitecture levels in wheel variants: Introduced the Windows `ctypes` CPU probe in the interpreter query and the `x86_64_v2` provider default for missing CPU data. It explains the failing path and the fallback expectation, but does not fix this failure.
- astral-sh/uv#23089 (merged), Fix macOS CPU detection on GraalPy: An earlier compatibility fix in the same interpreter probe subsystem, shipped with 0.13.8. It handles missing Darwin `errno` constants in the `sysctl` path, not a Windows `VirtualAlloc` argument error.

## Supporting evidence

- `CHANGELOG.md:102` records that the probe shipped in uv 0.13.8 on November 12, 2026. The 0.13.7
  release lacks the probe, and the reported 0.13.10 release was published November 24, 2026.
- The 0.13.10 source at `crates/uv-python-interpreter/python/get_interpreter_info.py:827` types the
  second `VirtualAlloc` argument as `ctypes.c_size_t` and passes `len(code)`. The exception handler
  at `crates/uv-python-interpreter/python/get_interpreter_info.py:937` is intended to serialize
  unavailable or failed CPU detection, but in this run the inspection subprocess instead exits.
- `crates/uv-python-interpreter/src/interpreter.rs:1274` rejects nonzero inspection exits before
  decoding metadata. When the query does return structured metadata, an unexpected CPU probe error
  warns without the wheel-variants preview and is fatal with it
  (`crates/uv-python-interpreter/src/interpreter.rs:1510`). The v2 default applies when the
  x86-64 wheel variant provider gets an interpreter platform without CPU data
  (`crates/uv-distribution/src/variant/x86_64.rs:73`), not when uv cannot inspect the interpreter.

## Search scope

Initial triage searched issues and pull requests for the exact build and error, the Windows CPU
probe, interpreter query failures, and wheel-variant fallback. Some indexed searches were
rate-limited; triage also checked PR listings, linked discussions, probe history, and release
sources for fixes. The wheel-variant tracker astral-sh/uv#22043 is an umbrella, and
astral-sh/uv#22861 concerns diagnostics for rejected wheels, not interpreter subprocess exits.
The similar Windows error in astral-sh/uv#22352 is a CPython shim startup failure, and
astral-sh/uv#11508 concerns startup output interfering with the interpreter query. Neither matches
this probe failure.
