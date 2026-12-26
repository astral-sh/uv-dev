# Dependency `Requires-Python` patch exclusions in `uv lock`, `uv sync`, and `pylock.toml`

Issue astral-sh/uv#24222

## Summary

Universal locking selects dependency releases for Python patch versions that their published `Requires-Python` excludes. With NetworkX on CPython 3.14.1, both project sync and sync from the exported PEP 751 lock install a release that immediately fails to import. pip rejects the same export. The cryptography example shows the same lock and export behavior for Python 3.9.0 and 3.9.1.

The reporter asks uv to honor exact patch exclusions separately from upper bounds or to warn and document when an exclusion falls inside the project's supported range.

## Classification

**Bug.** The report demonstrates a compatibility and interoperability problem. The resolution docs describe using dependency lower bounds and ignoring upper bounds. The observed lock selections show that this policy can also admit an explicitly excluded patch release. The same behavior reproduced on uv 0.13.12 and 0.14.0. [Resolution documentation](https://docs.astral.sh/uv/concepts/resolution/#universal-resolution)

The export retains the project-level `requires-python` and the locked package markers. Its package entries omit the optional `packages.requires-python` field. Adding that field to the NetworkX 3.7 entry in a copy of the export made uv reject it on 3.14.1. [PEP 751](https://peps.python.org/pep-0751/#packages-requires-python)

## Reproduction

**Reproducible.** Tested on Ubuntu 24.04 x86_64 against public PyPI, using uv 0.13.12 from `PATH` and uv 0.14.0 installed into the temporary test directory. The projects, environments, managed interpreter, and caches were isolated there.

### NetworkX on CPython 3.14.1

Create this `pyproject.toml` in a fresh directory.

```toml
[project]
name = "networkx-repro"
version = "0.1.0"
requires-python = ">=3.11"
dependencies = ["networkx>=3.0"]

[tool.uv]
package = false
```

Run each command separately so that the import failures do not stop the later checks.

```sh
uv python install 3.14.1
uv lock --python 3.14.1
uv sync --python 3.14.1
.venv/bin/python -c 'import networkx'
uv export --format pylock.toml --output-file pylock.toml
uv venv --python 3.14.1 pip-sync-env
uv pip sync --python pip-sync-env/bin/python pylock.toml
pip-sync-env/bin/python -c 'import networkx'
uv venv --python 3.14.1 pip-check
uv pip install --python pip-check/bin/python 'pip==26.3.1'
pip-check/bin/python -m pip install --dry-run -r pylock.toml
```

- Both uv versions locked and exported NetworkX 3.6.1 for `python_full_version < '3.12'` and 3.7 for `python_full_version >= '3.12'`. The latter release declares `Requires-Python: !=3.14.1,>=3.12`. Its export entry keeps the `>= '3.12'` marker and has no package-level `requires-python`. [NetworkX 3.6.1 metadata](https://pypi.org/pypi/networkx/3.6.1/json) · [NetworkX 3.7 metadata](https://pypi.org/pypi/networkx/3.7/json)
- `uv sync` and `uv pip sync` both exited 0 and installed NetworkX 3.7 on CPython 3.14.1. In both environments `import networkx` exited 1 in `dataclasses._add_slots` with `AttributeError: 'wrapper_descriptor' object has no attribute '__annotate__'`.
- pip 26.3.1 exited 1 with `ERROR: Package 'networkx' requires a different Python: 3.14.1 not in '!=3.14.1,>=3.12'`.
- With `requires-python = "!=3.14.1,>=3.12"` added to the NetworkX 3.7 entry in `pylock.explicit.toml`, `uv pip sync --python pip-sync-env/bin/python --dry-run pylock.explicit.toml` under uv 0.14.0 exited 2 and reported the incompatible Python version.

### cryptography on Python 3.9.0 and 3.9.1

Use a separate project with `name = "paramiko-repro"`, `requires-python = ">=3.9"`, and `dependencies = ["cryptography>=3.3"]`, keeping the same version and `[tool.uv]` settings. Run `uv lock --python 3.12` and `uv export --format pylock.toml --output-file pylock.toml`. The lock command used CPython 3.12.3. Both uv versions produced the following dependency markers in the lock and export.

| Locked release | Marker | Excluded patch selected by the marker |
| --- | --- | --- |
| `cryptography==47.0.0` | `python_full_version <= '3.9'` | 3.9.0 |
| `cryptography==51.0.1` | `python_full_version > '3.9'` | 3.9.1 |

Evaluating the exported markers selected the releases shown above. Both releases' PyPI metadata contains `!=3.9.0,!=3.9.1`, and neither exported entry has `requires-python`. The cryptography check was limited to locking, export, and marker evaluation. [cryptography 47.0.0 metadata](https://pypi.org/pypi/cryptography/47.0.0/json) · [cryptography 51.0.1 metadata](https://pypi.org/pypi/cryptography/51.0.1/json)

### Existing test coverage

- `crates/uv/tests/lock/lock.rs`, `lock_requires_python_not_equal`, snapshots the project's own exact patch and wildcard exclusions in the top-level `uv.lock` requirement.
- `crates/uv/tests/pip_install/pip_install.rs`, `pep_751_package_requires_python`, uses a hand-written `pylock.toml` and checks that uv rejects an incompatible explicit package-level requirement for an active entry and skips the check for a marker-excluded entry.
- `crates/uv/tests/project/export.rs`, `pylock_toml_filter_by_requires_python`, snapshots an export with the project's top-level `>=3.12` and the NumPy wheels selected for that range. These tests cover project exclusions, explicit package metadata on input, and export filtering. The reproduction exercises exclusions from dependency metadata through universal lock, export, and sync.

## Related

- astral-sh/uv#4022 discusses relaxing dependency `Requires-Python` upper bounds and includes a maintainer comment about packages excluding buggy CPython patch releases. astral-sh/uv#4086 implemented the lower-bound policy.
- astral-sh/uv#18164 reports project sync installing a dependency with an incompatible Python upper bound. The current report concerns exact patch exclusions and interoperability with pip.
- astral-sh/uv#21036 reports consecutive wildcard exclusions dropped from the project's top-level `requires-python` during lock serialization. astral-sh/uv#21045 fixed that behavior in uv 0.12.4.
- Related search results concern missing index metadata and an incompatible minimum for NetworkX (astral-sh/uv#13079 and astral-sh/uv#13086), the top-level Python range in `uv pip compile` (astral-sh/uv#15995), and explicitly configured pylock environment markers (astral-sh/uv#22594 and astral-sh/uv#22596).
