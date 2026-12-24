# uv run silently ignores PEP 723 inline script metadata in UTF-8 files with BOM

**Issue** astral-sh/uv#24213

## Summary

The reporter used `uv run test.py` with uv 0.14.0 and Python 3.13.5 on Windows 10. The script starts with a UTF-8 byte-order mark (BOM) immediately followed by a PEP 723 block declaring `requires-python = ">=3.10"` and `intelhex==2.3.0`. The reporter expected uv to install the declared dependency before running the script. Python instead reported `ModuleNotFoundError: No module named 'intelhex'`, and uv emitted no metadata warning. Adding a blank line before the block while retaining the BOM let the script run successfully.

## Classification

Initial triage classified this as a bug. The scripts guide describes automatic environment setup for declared inline dependencies. Python 3.13.5 compiled both BOM fixtures successfully, and the placement of the opening marker determined whether uv installed the dependency. The behavior also occurred on uv 0.13.12. [Declaring script dependencies](https://docs.astral.sh/uv/guides/scripts/#declaring-script-dependencies)

The uv 0.14.0 parser reads the file as bytes. Its opening-tag check accepts a marker at byte offset zero or immediately after CR or LF. With a BOM directly before the marker, the marker starts at offset three and the preceding byte is `BF`. This check returns absent metadata before TOML parsing. [Released parser](https://github.com/astral-sh/uv/blob/5fa93ac02c84eea0a6dd6eb672562b94d79a75a6/crates/uv-scripts/src/lib.rs#L506-L522)

The inline script metadata specification lets tools honor Python's encoding declaration and otherwise requires processing the file as UTF-8. It leaves handling of a leading BOM implicit. William Woodruff reads the requirement as plain `utf-8` decoding without stripping a BOM and suggested that uv's current behavior may be intentional. He recommends clarifying in the Python packaging standard whether tools should recognize a first-line metadata block after a UTF-8 BOM before uv changes its behavior. Shipping BOM support first could create a backward-compatibility obligation if the standard later rules out that behavior. [Inline script metadata specification](https://packaging.python.org/en/latest/specifications/inline-script-metadata/#specification) · [Maintainer interpretation](https://github.com/astral-sh/uv/issues/24213#issuecomment-8019664841) · [Standards clarification](https://github.com/astral-sh/uv/issues/24213#issuecomment-8048223828)

## Reproduction

Before the fix, the bug reproduced on Linux x86_64 with uv 0.14.0 and CPython 3.13.5, and with the installed uv 0.13.12 and CPython 3.12.3. The uv 0.14.0 Linux wheel and CPython 3.13.5 were installed in temporary directories. Each run used a temporary directory outside the repository, a clean environment with user configuration disabled, and a base interpreter verified to lack `intelhex`. Windows 10 was the reported platform. The reproduction was run on Linux.

With the desired uv and Python on `PATH`, create the byte variants and run them from a fresh directory.

```sh
python_executable=$(command -v python3)
uv_directory=$(dirname "$(command -v uv)")
cd "$(mktemp -d "${TMPDIR:-/tmp}/uv-24213.XXXXXX")" || exit 1
mkdir home tmp

"$python_executable" -I - <<'PY'
from codecs import BOM_UTF8
from importlib.util import find_spec
from pathlib import Path

assert find_spec("intelhex") is None
script = b'''# /// script
# requires-python = ">=3.10"
# dependencies = ["intelhex==2.3.0"]
# ///

import intelhex
'''
Path("test.py").write_bytes(BOM_UTF8 + script)
Path("no-bom.py").write_bytes(script)
Path("blank-line.py").write_bytes(BOM_UTF8 + b"\n" + script)
Path("test-crlf.py").write_bytes(BOM_UTF8 + script.replace(b"\n", b"\r\n"))
PY

env -i PATH="$uv_directory:/usr/bin:/bin" HOME="$PWD/home" TMPDIR="$PWD/tmp" \
    UV_CACHE_DIR="$PWD/cache" UV_PYTHON="$python_executable" UV_NO_CONFIG=1 \
    UV_NO_PYTHON_DOWNLOADS=1 UV_NO_BUILD=1 bash --noprofile --norc <<'SH'
uv run test.py
uv run no-bom.py
uv run blank-line.py
uv run test-crlf.py
SH
```

| Command | Observed result |
| --- | --- |
| `uv run test.py` | Exit 1 with `ModuleNotFoundError: No module named 'intelhex'`. No dependency installation or metadata warning appeared. |
| `uv run no-bom.py` | Installed one package and exited 0. |
| `uv run blank-line.py` | Installed one package and exited 0 with the BOM retained, confirming the reported workaround. |
| `uv run test-crlf.py` | Exit 1 with the same import error and no metadata warning on uv 0.14.0 with CPython 3.13.5. |

The existing integration test `run_pep723_script` in `crates/uv/tests/project/run.rs` checks that a first-line metadata block without a BOM installs the script dependency and takes precedence over workspace dependencies. The parser test `simple` in `crates/uv-scripts/src/lib.rs` checks first-line parsing without a BOM. Neither fixture covers the BOM case.

## Proposed fix

The draft patch accepts a PEP 723 opening marker immediately after a leading UTF-8 BOM and keeps the BOM in the script prelude when updating metadata. The two metadata insertion paths, used by `uv init --script` and `uv add --script`, separate the BOM from the body so it stays at byte zero when they write the script.

Before the fix, both parent regression tests passed with snapshots of the failure. With the corrected expectations, the run test failed with the missing import and the init test failed because initialization succeeded for an already annotated script. The init and add writer fixtures also failed because both placed the BOM after the metadata. A separate add reproduction on an already annotated script wrote a second metadata block above the unrecognized one.

Eight focused debug-profile integration tests passed on Linux with the draft patch. They covered dependency installation for the parent run regression, refusal to reinitialize the annotated script, init-to-run and add-to-update-to-run round trips that preserve the BOM, and existing PEP 723 and shebang behavior. The debug binary also installed `intelhex==2.3.0` and ran the original fixture with CRLF line endings on CPython 3.13.18. Rust formatting and `git diff --check` passed.

## Related

- astral-sh/uv-dev#3807 is the open draft that adds BOM support.
- astral-sh/uv-dev#3806 supplied the parent run and init regression tests.
- astral-sh/uv#22624 (open) skips invalid `# /// script` matches so they do not hide a later valid block. Its patch keeps the line-start requirement that rejects the opener directly after a BOM.
- astral-sh/uv#6700 (closed) reports silently skipped dependencies when bare blank lines interrupt the metadata block after a recognized opener.
- astral-sh/uv#6704 (merged) adds a diagnostic for interrupted blocks once uv recognizes the opener.
- astral-sh/uv-dev#99, reviewed through astral-sh/uv#18617, also skips misleading earlier matches and retains the line-start requirement.
- Other related reports concern invocation (astral-sh/uv#8317 and astral-sh/uv#9483), closing-tag whitespace (astral-sh/uv#10918 and astral-sh/uv#20944), and BOM handling for `.python-version` (astral-sh/uv#23568).
