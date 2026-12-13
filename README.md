# `uv pip install` does not reject or filter `python_version == '3.1*'` on Python 3.13

Issue: astral-sh/uv#23732

Classification: bug

## Summary

The reporter saw uv 0.13.7 plan to install `six` without warning for
`python_version == '3.1*'` on CPython 3.13.9 on Windows 11 (reported as x86).
The same behavior reproduces on Linux with the reported uv version and with uv
0.13.12. pip 25.2 skips the requirement in the same environment. The expectation
is to skip the requirement or surface the invalid comparison, not to install
unconditionally.

## Classification

This is a marker-handling bug, not a request to support `3.1*` as a wildcard.
The PEP 440 prefix suffix is `.*`. The PyPA dependency specifier specification
allows installers to reject an invalid version operand or fall back to string
comparison. The string `3.13` is not equal to `3.1*`. Before the fix, the version
comparison parser returned no expression when version parsing rejected the
operand. Both requirement parsing and standalone marker parsing defaulted a
missing marker to true, so the dependency became unconditional. To target only
Python 3.1, use `six; python_version == '3.1'`. No regression was reported or
established.

## Reproduction

**Outcome: reproducible.** Tested on Ubuntu 24.04.5 LTS (Linux x86_64) with a
fresh CPython 3.13.9 virtual environment, the installed uv 0.13.12, and the uv
0.13.7 binary from its PyPI wheel. Windows was not tested. No project or
requirements file is needed. Downloads, the virtual environment, and caches
were isolated in a temporary directory with no user configuration loaded.

```sh
scratch=$(mktemp -d)
cd "$scratch"
mkdir home tmp
export HOME="$scratch/home" TMPDIR="$scratch/tmp"
export UV_CACHE_DIR="$scratch/uv-cache" UV_PYTHON_INSTALL_DIR="$scratch/python"
export UV_NO_CONFIG=1 UV_NO_BUILD=1 PIP_CONFIG_FILE=/dev/null

uv python install --no-bin 3.13.9
uv venv --managed-python --python 3.13.9 .venv
export VIRTUAL_ENV="$scratch/.venv"
uv pip install --target ./uv-0.13.7 'uv==0.13.7'

./uv-0.13.7/bin/uv pip install --dry-run "six; python_version == '3.1*'"
uv pip install --dry-run "six; python_version == '3.1*'"
uv pip install --dry-run "six; python_version == '3.1.*'"
uv pip install --dry-run "six; python_version == '3.13.*'"

.venv/bin/python -m ensurepip
.venv/bin/python -m pip --isolated --disable-pip-version-check install --dry-run \
    --only-binary :all: "six; python_version == '3.1*'"
```

- Both uv versions exit 0 with `Would install 1 package` and `+ six==1.17.0`,
  with no warning in default output. The dry run does not install `six`.
- Both uv versions report `Would make no changes` for the valid non-matching
  `3.1.*` and plan to install `six` for the valid matching `3.13.*`.
- The bundled pip 25.2 exits 0 and prints
  `Ignoring six: markers 'python_version == "3.1*"' don't match your environment`.

The parent regression from astral-sh/uv-dev#3441 also reproduced the behavior
on the uv 0.13.15 checkout with CPython 3.13.18: `uv pip install --dry-run`
planned to install `six`, and `uv add --frozen` saved the dependency without its
marker, so a later `uv sync` installed it. Both parent tests passed with those
expectations before the fix. A locked dependency edge with a reversed malformed
comparison also became unconditional during `uv sync --frozen`, even though the
manifest still contained a valid, non-matching marker.

## Fix

**Outcome: fixed.** The shared PEP 508 parser now rejects a bare trailing `*`
in a version comparison, regardless of operand order, before it can discard the
comparison. The diagnostic explains that a version wildcard must use `.*`.
Valid wildcard matching and the separate `in` / `not in` parsing paths are
unchanged.

- `dry_run_install_invalid_python_version_wildcard` now checks that the reported
  dry run fails with the marker diagnostic rather than planning an install.
- `add_invalid_python_version_wildcard` now checks that `uv add --frozen`
  reports the same error, leaves `pyproject.toml` unchanged, and that a subsequent
  sync has no dependency to install.
- `sync_frozen_invalid_python_version_wildcard` generates a lockfile, confirms
  frozen sync skips the dependency with a valid `3.14.*` marker on Python 3.13,
  then confirms that a malformed reversed marker on the locked edge fails to
  deserialize instead of making the dependency unconditional.

All three regression expectations failed against the original parser and passed
after the fix. The final debug-profile run also passed `dry_run_install`,
`add_frozen`, and `sync::frozen`. The formatting and diff whitespace checks
passed. A direct manifest probe with a reversed malformed marker and builds
disabled also no longer locked or installed `six`; the existing metadata
fallback reports a build-disabled error in that configuration.

## Related

- astral-sh/uv-dev#3441: Parent regression tests for the dry-run and frozen-add paths.
- astral-sh/uv#23659 (closed, not planned): `uv pip compile` drops a `python_version` equality marker when whitespace follows an otherwise valid `.*`. It reaches the same discarded-comparison fallback, but the input here is missing the dot.
- astral-sh/uv-dev#3400 (open): The proposal for astral-sh/uv#23659 consumes trailing ASCII whitespace only after recognizing `.*`. It does not accept `3.1*` or change the handling of an invalid marker.
- astral-sh/uv#23731 (open): The same install dry-run symptom on Python 3.13, but the operand fails the version-list parser for `in`. The containment-specific discussion in astral-sh/uv#21310 does not cover malformed equality markers.
- astral-sh/uv#23447 repairs missing dots in package version constraints;
  astral-sh/uv#23454 keeps that repair from rewriting markers. Neither changes
  marker parsing for this input.
- astral-sh/uv#23603 has similar dry-run output but concerns operand order for
  `~=`, not a discarded marker.

Pull request: https://github.com/astral-sh/uv-dev/pull/3442
