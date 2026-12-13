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
comparison. The string `3.13` is not equal to `3.1*`. In the checkout,
`parse_version_expr` in `crates/uv-pep508/src/marker/parse.rs` returns no expression
when `VersionPattern` rejects the operand, and requirement parsing in
`crates/uv-pep508/src/lib.rs` defaults the missing marker to true. That explains
the unconditional plan; it is not a successful wildcard match. To target only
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

No integration test for this exact malformed operand was found. In
`crates/uv/tests/pip_install/pip_install.rs`, `dry_run_install` snapshots a planned
installation for an unmarked requirement, and `editable_url_with_marker` checks
that a valid non-matching marker excludes a URL dependency. In
`crates/uv-pep508/src/marker/tree.rs`, `test_marker_version_star` checks that a
valid `3.7.*` marker matches Python 3.7. None checks the missing-dot fallback.

## Related

- astral-sh/uv#23659 (closed, not planned): `uv pip compile` drops a `python_version` equality marker when whitespace follows an otherwise valid `.*`. It reaches the same discarded-comparison fallback, but the input here is missing the dot.
- astral-sh/uv-dev#3400 (open): The proposal for astral-sh/uv#23659 consumes trailing ASCII whitespace only after recognizing `.*`. It does not accept `3.1*` or change the handling of an invalid marker.
- astral-sh/uv#23731 (open): The same install dry-run symptom on Python 3.13, but the operand fails the version-list parser for `in`. The containment-specific discussion in astral-sh/uv#21310 does not cover malformed equality markers.
- astral-sh/uv#23447 repairs missing dots in package version constraints;
  astral-sh/uv#23454 keeps that repair from rewriting markers. Neither changes
  marker parsing for this input.
- astral-sh/uv#23603 has similar dry-run output but concerns operand order for
  `~=`, not a discarded marker.
