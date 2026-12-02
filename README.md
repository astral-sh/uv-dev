# failure to inspect Python interpreter graalpy-25.0.5.1-windows-amd64

Issue: astral-sh/uv#23501

Classification: bug

## Summary

cibuildwheel's weekly Windows Server 2025 x86_64 job invokes uv 0.13.10 with
`uv venv <venv> --python <path-to-graalpy.exe>` using GraalPy 25.0.5.1. The interpreter starts
uv's inspection script, but the Windows CPU-feature probe raises `_ctypes.ArgumentError: argument 2:`
at `VirtualAlloc`. The subprocess exits with code 1 and uv stops before creating the environment.
The reporter asks why the `x86_64_v2` fallback does not apply.

## Draft response

Your traceback shows that uv's Windows CPU probe fails while inspecting GraalPy, before `uv venv`
can create the environment. The v2 fallback in astral-sh/uv#22832 applies when uv gets interpreter
metadata without CPU information; in your run, the inspection process exits before returning that
metadata. This is a bug in the inspection path. The next step is to reproduce the probe with this
GraalPy build on Windows to find out why the exception escapes. If you need a temporary CI
workaround, try pinning uv to 0.13.7, which predates the probe.

## Classification

The traceback and release source place the failure in uv's CPU probe during interpreter inspection,
not in venv creation or wheel selection. The inspection failure is a bug even though the reason
the `ctypes` exception escapes the probe's handler remains unconfirmed. No earlier report or fix
for this Windows failure was found. The earlier GraalPy fix covers a different macOS code path,
so this is not a recurrence of that fixed bug.

## Related

- astral-sh/uv#22832 (merged), Support x86-64 microarchitecture levels in wheel variants: Introduced the Windows `ctypes` CPU probe in the interpreter query and the `x86_64_v2` provider default for missing CPU data. It explains the failing path and the fallback expectation, but does not fix this failure.
- astral-sh/uv#23089 (merged), Fix macOS CPU detection on GraalPy: An earlier compatibility fix in the same interpreter probe subsystem, shipped with 0.13.8. It handles missing Darwin `errno` constants in the `sysctl` path, not a Windows `VirtualAlloc` argument error.

## Supporting evidence

- `CHANGELOG.md:102` records that the probe shipped in uv 0.13.8 on November 12, 2026. The 0.13.7 tag lacks the probe; the reported 0.13.10 release was published November 24, 2026. The temporary pin avoids this probe but was not tested end to end on Windows.
- The 0.13.10 source at `crates/uv-python-interpreter/python/get_interpreter_info.py:827` types the second `VirtualAlloc` argument as `ctypes.c_size_t` and passes `len(code)`. The call at line 841 matches the reported traceback. The handler at `crates/uv-python-interpreter/python/get_interpreter_info.py:937` is intended to serialize unavailable or failed CPU detection. The report shows that this invocation instead terminates; the source and traceback alone do not establish why.
- In 0.13.10, `crates/uv-python-interpreter/src/interpreter.rs:1274` rejects a nonzero inspection exit before decoding the metadata. If inspection returns structured data, `crates/uv-python-interpreter/src/interpreter.rs:1510` distinguishes unavailable CPU data from unexpected probe errors. Structured unexpected errors warn without the wheel-variants preview and are fatal with it. The x86-64 provider uses v2 when CPU data is absent (`crates/uv-distribution/src/variant/x86_64.rs:73`); it cannot recover a failed interpreter query.

## Search scope

Searched open and closed issues and open, closed, and merged PRs with authenticated `gh` for the exact GraalPy build, inspection error, `_windows_x86_64_cpu_info`, `VirtualAlloc`, and `_ctypes.ArgumentError`, then for interpreter query failures, Windows/GraalPy `ctypes`, CPUID, CPU detection, microarchitecture, and wheel-variant fallback. Some indexed searches were rate-limited; checked the all-state PR listing, linked discussions, probe history, and release sources for fixes. The wheel-variant tracker astral-sh/uv#22043 is an umbrella, and astral-sh/uv#22861 concerns diagnostics for rejected wheels, not interpreter subprocess exits. The similar Windows error in astral-sh/uv#22352 is a CPython shim startup failure, and astral-sh/uv#11508 concerns startup output interfering with the interpreter query. Neither matches this probe failure.
