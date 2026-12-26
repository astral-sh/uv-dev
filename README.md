# `uv lock` / `uv sync` and PEP 751 `pylock.toml` export ignore `!=` point-release exclusions in dependency `Requires-Python` (e.g., `networkx` on Python 3.14.1, `cryptography` on 3.9.0–3.9.1)

Issue astral-sh/uv#24222

Classification **bug**

## Summary

The reporter used uv 0.14.0. On CPython 3.14.1, the reported `uv.lock` selects `networkx==3.7` for Python 3.12 and later. Both `uv sync --python 3.14.1` and `uv pip sync pylock.toml` reportedly succeed, then `import networkx` fails with `AttributeError: 'wrapper_descriptor' object has no attribute '__annotate__'`. After `uv export --format pylock.toml`, pip 26.3.1 reportedly rejects the selected package in `pip install --dry-run -r pylock.toml` because `3.14.1` is outside `!=3.14.1,>=3.12`.

The second example has a project range of `>=3.9`. The reporter sees `cryptography==47.0.0` on `python_full_version <= '3.9'` and `cryptography==51.0.1` on `python_full_version > '3.9'`, admitting 3.9.0 and 3.9.1 respectively. Both releases exclude both patch versions. The reporter asks for exact dependency exclusions to be honored or for lock/export to warn and document the limitation.

astral-sh/uv#4022 and astral-sh/uv#4086 explain the lower-bound policy. astral-sh/uv#18164 describes an upper-bound sync symptom. astral-sh/uv#21036 and astral-sh/uv#21045 cover a separate project-level serialization bug. The reported patch exclusions affect locking, sync, and pip interoperability. The source and published metadata confirm the compatibility gap. The CLI outcomes are from the report.

## Draft response

Thanks for the two examples. In uv 0.14.0, locking compares dependency `Requires-Python` lower bounds, so it can select a release that excludes your exact Python patch version. The pylock export carries that selection forward without a package-level `requires-python` field. `uv pip sync` checks the field when it is present, so with this export it has no package-level exclusion to check. In your example, pip reports the incompatibility from the selected distribution's metadata.

For now, add `!=3.14.1` to your project's `requires-python`, regenerate the lock and export, and sync with a supported patch release. You can apply the same workaround for Python 3.9.0 and 3.9.1 if you can exclude them from your supported range.

## Classification

uv 0.14.0 compares dependency Python lower bounds, so a lock can select a release on a Python patch version that its published metadata excludes. The pylock exporter carries those pins forward and omits the optional per-package requirement that uv's pylock reader checks. The earlier fixes concern upper-bound policy or project-level range serialization. There is no evidence of a previous fix for this dependency behavior or an item tracking the same problem.

uv 0.14.0 was published on December 17, 2026. The lower-bound comparison is present in that release and in the December 23 checkout. uv 0.12.4 shipped the separate wildcard-serialization fix on August 13, 2026. [uv 0.14.0 release](https://github.com/astral-sh/uv/releases/tag/0.14.0) · [uv 0.12.4 release](https://github.com/astral-sh/uv/releases/tag/0.12.4)

## Supporting evidence

- PyPI confirms `!=3.14.1,>=3.11` for NetworkX 3.6.1 and `!=3.14.1,>=3.12` for NetworkX 3.7. It confirms `!=3.9.0,!=3.9.1,>=3.8` for cryptography 47.0.0 and `!=3.9.0,!=3.9.1,>=3.9` for cryptography 51.0.1. [NetworkX 3.6.1](https://pypi.org/pypi/networkx/3.6.1/json) · [NetworkX 3.7](https://pypi.org/pypi/networkx/3.7/json) · [cryptography 47.0.0](https://pypi.org/pypi/cryptography/47.0.0/json) · [cryptography 51.0.1](https://pypi.org/pypi/cryptography/51.0.1/json)
- The resolver calls `RequiresPython::is_contained_by` on a candidate's Python specifiers. It takes the lower endpoint of their bounding range. An exclusion inside the range disappears from that comparison. An exclusion at the lower endpoint can still shift that endpoint, which is relevant when interpreting the cryptography forks. Project sync builds an installation resolution from the locked pins and the target's markers and wheel tags. [Resolver check](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-resolver/src/resolver/mod.rs#L2007) · [Lower-bound comparison](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-distribution-types/src/requires_python.rs#L265) · [Project sync](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-environment-operations/src/sync.rs#L172)
- Project export uses `PylockToml::from_lock`. It copies the lock's top-level Python requirement and each exported package's marker, and sets package-level `requires_python` to `None`. The uv pylock reader checks the full specifier against `python_full_version` when a selected package has the field. PEP 751 makes the field optional and requires installers to check it when present. [Export command](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-project-commands/src/export.rs#L689) · [Top-level requirement](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-lock/src/lock/export/pylock_toml.rs#L774) · [Package entry](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-lock/src/lock/export/pylock_toml.rs#L966) · [Package check](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-lock/src/lock/export/pylock_toml.rs#L1211) · [PEP 751](https://peps.python.org/pep-0751/#packages-requires-python)
- The existing exact-patch test puts `!=3.10.9, !=3.10.10` on the project's own `requires-python` and snapshots the top-level lock field. A focused dependency test could exercise an interior patch exclusion with an allowed adjacent patch, and check the resulting sync and export behavior. The CLI runs and the import traceback are from the report. Verification here covered source and published metadata. [Existing lock test](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/tests/lock/lock.rs#L10155)

## Related

- astral-sh/uv#4022 (closed issue), Discarding upper-bounds on `Requires-Python`. The lower-bound policy discussion includes a maintainer comment acknowledging that packages have used patch exclusions for buggy CPython releases. The issue tracks relaxing dependency upper bounds. The requested treatment of exact exclusions and the pylock behavior have no resolution there.
- astral-sh/uv#4086 (merged pull request), Ignore upper-bounds on `Requires-Python`. Introduced lower-bound-only dependency checks to avoid caps such as `<4` and closed astral-sh/uv#4022. This is the history of the policy that can skip an interior exclusion.
- astral-sh/uv#18164 (closed issue), uv lock does not capture requires-python metadata from packages. Reports that project sync succeeds with an incompatible dependency. The maintainer response addressed dependency upper bounds, and the reporter closed the issue. The current report adds exact patch exclusions and pip rejecting the exported lock.
- astral-sh/uv#21036 (closed issue), Double `requires-python` exclusion gets ignored. Two adjacent wildcard exclusions in the project's own `requires-python` were dropped when serializing the top-level range in `uv.lock`. The current exclusions come from dependency metadata during candidate selection.
- astral-sh/uv#21045 (merged pull request), Preserve consecutive Python minor-version exclusions. Fixed the top-level serialization bug in astral-sh/uv#21036 and shipped in uv 0.12.4. The existing exact-patch test also sets the exclusions on the project itself. Dependency compatibility still uses lower-bound semantics in uv 0.14.0.

## Search scope

Searched open and closed astral-sh/uv issues by package and Python version, literal `!=` specifiers, the `wrapper_descriptor` / `__annotate__` error, and pip's `requires a different Python` error. Searched separately for incompatible lock and sync results, pylock export and consumption, warning requests, lower-bound checks, and exclusion fixes. Searched pull requests with authenticated `gh`, supplementing rate-limited text searches with open, closed, and merged PR listings and linked fixes. Ruled out astral-sh/uv#13079 and astral-sh/uv#13086, which handle a missing index annotation and an incompatible minimum despite involving NetworkX, and astral-sh/uv#15995, which concerns the top-level range written by `uv pip compile`. Astral-sh/uv#22594 and astral-sh/uv#22596 handle explicitly configured pylock environment markers.
