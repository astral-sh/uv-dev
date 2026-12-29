# uv venv should create activate scripts under .venv/bin/activate (not in ./Scripts/) when on MSYS (with env MSYSTEM defined)

**Issue** astral-sh/uv#24226

**Classification** duplicate

## Summary

The reporter uses MSYS2 UCRT64 on Windows 11 x64 and asks `uv venv` to create the executables and activation scripts in `.venv/bin/` when `MSYSTEM` is defined. They see `.venv/Scripts/` and describe trouble using virtual environments across uv and MSYS2 Python. They also mention CLANG64 and did not pin a uv or Python version in the issue.

The open discussion at astral-sh/uv#3573 already covers the `bin/` layout and contains the reporter’s UCRT64 example. astral-sh/uv#20953 explicitly proposed MSYS2-aware creation, and its discovery PR, astral-sh/uv#20956, closed unmerged.

## Draft response

For a virtual environment created with standard Windows Python, use `source .venv/Scripts/activate` from MSYS2 Bash. uv writes activation scripts to the directory specified by the selected Python’s virtual environment layout. The compatibility issue with MSYS2’s MinGW Python and its `bin/` layout is already tracked in astral-sh/uv#3573, where you posted the UCRT64 example. Please continue the discussion there.

## Classification

astral-sh/uv#3573 is open and already covers the MSYS2 Python compatibility gap, including the need to handle `bin/` environments and the same reporter’s UCRT64 example of `uv venv` creating `Scripts/`. The related merged changes addressed existing-environment lookup and activation path handling. The MSYS2 detection proposal’s linked PR closed unmerged, so the evidence supports an ongoing compatibility issue.

## Related

- astral-sh/uv#3573 (open issue), Unknown operation system: mingw_x86_64_ucrt. The original report identifies the MinGW Python interpreter error and the `bin/` layout as two parts of MSYS2 compatibility. A maintainer discussed supporting `bin/` on Windows, and the same reporter later documented both the failed MSYS2 Python probe and the successful UCRT64 `uv venv` creation that produced `Scripts/`.
- astral-sh/uv#20953 (closed issue), Feature Request: Add MSYS2 environment detection via `$MINGW_PREFIX`. Explicitly requested shell-environment detection and `bin/` virtual environments for MSYS2 Python, alongside broader interpreter selection and validation changes. Its linked implementation attempt, astral-sh/uv#20956, closed unmerged.
- astral-sh/uv#20956 (closed pull request), feat(python): add MSYS2 environment discovery via MINGW_PREFIX (astral-sh/uv#20953). Linked to astral-sh/uv#20953. The diff added `$MINGW_PREFIX/bin` to the interpreter search and left virtual environment creation outside its scope. It closed unmerged.
- astral-sh/uv#1251 (closed issue), Support msys2 python. An earlier report identified Windows assumptions about `Scripts/` versus `bin/` for MSYS2 Python. The refactor linked in its timeline retained a `bin/` fallback when locating an interpreter in an existing environment.
- astral-sh/uv#2102 (merged pull request), Centralize virtualenv path construction. The refactor linked from astral-sh/uv#1251 kept the Windows `bin/python.exe` fallback for existing environments and passed the paths actually created by `uv venv` back to its callers.

## Supporting evidence

- The UCRT64 follow-up in astral-sh/uv#3573 shows two workflows. Using `uv pip list` with the MSYS2-created `.venv/bin/python.exe` failed inspection with `Unknown operating system: mingw_x86_64_ucrt_gnu`. After running `uv venv --python 3.14`, the reporter sourced `.venv/Scripts/activate` and ran `uv pip list` and the environment’s Python. The follow-up also reports different results from bare `pip list`, whose executable was unspecified.
- The creator writes executables and activators under the selected interpreter’s reported scripts directory. Shell detection governs the displayed activation command. The Bash activator has MSYS/Cygwin pathname conversion via `cygpath`. [Virtual environment creation](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-virtualenv/src/virtualenv.rs#L205-L212) · [Activation script output](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-virtualenv/src/virtualenv.rs#L526-L542) · [Shell command selection](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv/src/commands/venv.rs#L388-L407) · [Bash activator](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-virtualenv/src/activator/activate#L83-L103)
- On Windows, the creator separately hardcodes `Scripts` as the activators' `BIN_NAME`. If a successfully probed interpreter reports a `bin/` scripts directory, uv writes the activator to `.venv/bin/activate`, but sourcing it in Bash prepends `.venv/Scripts/` to `PATH`. [Directory selection](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-virtualenv/src/virtualenv.rs#L205-L212) · [Template rendering](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-virtualenv/src/virtualenv.rs#L526-L542) · [Bash PATH update](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-virtualenv/src/activator/activate#L102-L104)
- Windows environment lookup can find `bin/python.exe` in an existing environment, and the probe can still reject the MinGW platform string. The reported UCRT64 platform error occurs before uv reads the interpreter's virtual environment scheme. A change to `BIN_NAME` would leave that probe failure in place. [Existing environment lookup](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-python-interpreter/src/virtualenv.rs#L60-L78) · [Platform parsing](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-python-interpreter/python/get_interpreter_info.py#L421-L447) · [Unknown-platform error](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-python-interpreter/python/get_interpreter_info.py#L603-L613) · [Probe order](https://github.com/astral-sh/uv/blob/26bb5c78b06c26b55bf29f766eeb5ab703ad0f1d/crates/uv-python-interpreter/python/get_interpreter_info.py#L918-L924)
- The MSYS2 activation command fix in astral-sh/uv#5956 shipped in uv 0.2.35 and retained the `Scripts/` directory. The fish fix in astral-sh/uv#19703 changed path conversion within `activate.fish`. Both fixes address how to activate an already-created environment.

## Windows interoperability in MSYS2

The reporter wants to keep using Windows-layout virtual environments from MSYS2 even if `bin/` becomes the default there. They propose a `FORCE_WINDOWS_VENV` override to keep the `Scripts/` layout while leaving `MSYSTEM` available to other MSYS2 tools. The UCRT64 example in astral-sh/uv#3573 already demonstrates the Windows-layout workflow with `uv venv --python 3.14`. [Reporter clarification](https://github.com/astral-sh/uv/issues/24226#issuecomment-8170343237)

A contributor proposed deriving `BIN_NAME` from the selected interpreter's scripts directory so the activators use the same path as creation. Native Windows CPython reports `Scripts/` even when launched from MSYS2 Bash. A shell-based layout override for native Windows Python remains a design proposal. [Contributor follow-up](https://github.com/astral-sh/uv/issues/24226#issuecomment-8190627060)

## Search scope

Searched open and closed issues and open, closed, and merged PRs in astral-sh/uv for `MSYSTEM`, `MSYS2`, `UCRT64`, `CLANG64`, `MINGW_PREFIX`, the activation paths, and the platform strings `mingw_x86_64_ucrt` and `mingw_x86_64_ucrt_gnu`. Searched separately for Windows virtual environment layout, Git Bash and Cygwin activation, interpreter discovery and `sysconfig`, and merged path fixes. PR keyword queries returned no matches, so PR evidence came from linked records and diffs, plus checks of recent and open PR listings. Ruled out astral-sh/uv#4984 and astral-sh/uv#5956 as activation command formatting, astral-sh/uv#19702 and astral-sh/uv#19703 as fish `PATH` conversion, and astral-sh/uv#15800 and astral-sh/uv#17621 as general cross-platform alias requests. Reviewed the checkout source and historical release evidence. Validation was source-based.
