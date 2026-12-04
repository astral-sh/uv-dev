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
CPU probe, not wheel selection. In this GraalPy build, `ctypes.ArgumentError` inherits directly
from `BaseException`, so the probe's `except Exception` handler does not catch it.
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

The parent regression `create_venv_graalpy_cpu_probe` in `crates/uv/tests/python/venv.rs` uses the
exact Windows GraalPy archive and asserts the inspection traceback and missing venv. The nearby
`create_venv` test uses CPython, and `python_find_script_interpreter_error_chain` in
`crates/uv/tests/python/python_find.rs` checks subprocess error reporting with a Unix shell fixture
that exits 42. Neither covers the GraalPy CPU probe. No separate manifestation was demonstrated
that would require extending another test module.

## Fix

**uv-side fix proposed, not merged.** astral-sh/uv#23506 catches `ctypes.ArgumentError` and
`NotImplementedError` at `VirtualAlloc` and reports CPU data as unavailable. This lets interpreter
inspection continue and allows the x86-64 wheel provider to use its v2 default. The PR attributes
the argument failure to GraalPy 25.0 on Windows lacking the `c_ulonglong` setter used by
`ctypes.c_size_t`. The reviewer who suggested upgrading GraalPy also found this targeted
workaround acceptable in the inline review; that feedback is not a formal PR approval.

The PR adds a Windows test that injects a `VirtualAlloc` argument error and asserts that a v2 wheel
installs with the wheel-variants preview enabled. It does not exercise venv creation with the actual
GraalPy binary. An end-to-end check of a PR build with GraalPy 25.0.5.1 on native Windows is not
recorded in this handoff.

**Upstream upgrade option.** The issue discussion reports that GraalPy 25.1 fixes the upstream
issue and recommends upgrading. Oracle's `graal-25.1.3` release provides
`graalpy3.12-25.1.3-windows-amd64.zip`. In that tag, `_ctypes.c` creates `ctypes.ArgumentError`
with `PyErr_NewException` and no explicit base; `errors.c` defaults the base to `Exception`.
That addresses the exception hierarchy that bypassed uv's handler in 25.0.5.1, but does not by
itself establish whether the `VirtualAlloc` call succeeds. The newer build has not been tested
with uv here. Next, rerun the cibuildwheel job with GraalPy 25.1.x and the same uv 0.13.10 to
confirm that interpreter inspection completes and the venv is created.

For GraalPy 25.0.5.1, the failure occurs in
`crates/uv-python-interpreter/python/get_interpreter_info.py`. The earlier local fix investigation
could not change this file because it was outside its permitted production paths (`crates/*/src/`).
The Rust code embeds the Python script verbatim and rejects a nonzero query exit; it cannot use
the CPU fallback without the interpreter metadata. Handling the failure at the Python probe
avoids changing Rust's treatment of other interpreter failures.

Focused checks under Wine 10.0 reproduced the original failure with uv 0.13.10 and the exact
Windows GraalPy binary. A direct invocation of the checkout's probe confirmed that `Exception`
does not catch the error but `ctypes.ArgumentError` does. The unmodified full query exited 1 with
no JSON; a scratch copy that caught `ctypes.ArgumentError` around `VirtualAlloc` exited 0 and
returned `result: success` with `cpu_info.unavailable`. This validates the probe behavior, not a
patched uv binary. The Windows Cargo test harness was not run; the released uv binary reproduced
the behavior asserted by the parent test.

## Related

- astral-sh/uv#23506 (open), Fixes for GraalPy: Proposes the uv-side Windows probe fallback and a test that checks v2 wheel selection when `VirtualAlloc` raises a `ctypes` argument error.
- astral-sh/uv#22832 (merged), Support x86-64 microarchitecture levels in wheel variants: Introduced the Windows `ctypes` CPU probe in the interpreter query and the `x86_64_v2` provider default for missing CPU data. It explains the failing path and the fallback expectation, but does not fix this failure.
- astral-sh/uv#23089 (merged), Fix macOS CPU detection on GraalPy: An earlier compatibility fix in the same interpreter probe subsystem, shipped with 0.13.8. It handles missing Darwin `errno` constants in the `sysctl` path, not a Windows `VirtualAlloc` argument error.
- astral-sh/uv-dev#3195 adds the Windows GraalPy regression test that captures the failure.

## Supporting evidence

- `CHANGELOG.md:102` records that the probe shipped in uv 0.13.8 on November 12, 2026. The 0.13.7
  release lacks the probe, and the reported 0.13.10 release was published November 24, 2026.
- The 0.13.10 source at `crates/uv-python-interpreter/python/get_interpreter_info.py:827` types the
  second `VirtualAlloc` argument as `ctypes.c_size_t` and passes `len(code)`. The exception handler
  at `crates/uv-python-interpreter/python/get_interpreter_info.py:937` is intended to serialize
  unavailable or failed CPU detection, but GraalPy's exception hierarchy bypasses it.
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
