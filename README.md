# tool-install-locks: build requirements of an sdist are installed from a wheel for another platform

Issue: astral-sh/uv#23593

Classification: bug

## Summary

On Ubuntu 26.04.1 LTS (WSL2) x86_64 with managed CPython 3.15.2, enabling
`tool-install-locks` causes `uv tool install` to put NumPy's macOS wheel in the isolated build
environment for `numexpr==2.14.2`. This is the same failure pattern as the project-sync bug in
astral-sh/uv#5836, fixed by astral-sh/uv#5845, but on the tool-install preview path introduced
by astral-sh/uv#18937.

The reporter ran `uv tool install --python 3.15 --with numexpr==2.14.2 pycowsay -v` with and
without `--preview-features tool-install-locks`, using separate empty caches and scratch tool
directories with `UV_PREVIEW_FEATURES` unset. With the preview, `numexpr` has to build from
source, the build resolver selects `numpy-2.5.5-cp315-cp315-macosx_10_15_x86_64.whl`, and
`setuptools.build_meta.get_requires_for_build_wheel` fails with a NumPy import error that lists
`_multiarray_umath.cpython-315-darwin.so` on Linux. Without the preview, the same install
selects the manylinux wheel and succeeds. A cached, already-built `numexpr` wheel bypasses the
failing build. The reporter saw this on uv 0.13.9, 0.13.12, and 0.13.13.

## Draft response

Your logs show that the macOS NumPy wheel was installed into the Linux build environment, not
just read for metadata. This matches the failure we fixed for project sync in astral-sh/uv#5845,
but it occurs on the tool-lock preview path. For now, omit `--preview-features tool-install-locks`
if you don't need the tool lockfile. The next step is a fresh-cache regression test for a source
distribution that needs the same platform-specific dependency at build time and at runtime.

## Classification

Installing a macOS wheel into an isolated Linux build environment is incorrect. The report
shows the same failure class as the previously fixed project-sync bug on a different command
path. No open issue or pull request tracks this tool-install recurrence. The reported versions
do not establish when the preview path first became affected or that project sync regressed.

## Supporting evidence

- The checkout's `crates/uv-tool-commands/src/install.rs:704` selects universal resolution with
  the preview and platform-specific resolution without it. On a fresh install it passes the
  same state to resolution and synchronization (`crates/uv-tool-commands/src/install.rs:934`
  and `crates/uv-tool-commands/src/install.rs:1048`). Universal resolution supplies no platform
  tags (`crates/uv-environment-operations/src/lib.rs:1551`); the isolated build resolver asks
  for the interpreter's tags (`crates/uv-dispatch/src/lib.rs:367`).
- The in-memory version-response index is keyed by package or package/index, not resolver
  tags (`crates/uv-resolver/src/resolver/index.rs:18`), while wheel eligibility in a version map
  depends on the tags under which it was built (`crates/uv-resolver/src/version_map.rs:905`).
  This makes reuse of universal version responses a concrete lead. Project lock builds and
  project sync fork the state (`crates/uv-lock-operations/src/lock.rs:774` and
  `crates/uv-project-commands/src/sync.rs:527`). The failing command was not rerun during triage;
  the exact lookup that supplied the wheel in the reported run has not been traced.

## Related

- astral-sh/uv#5836 (closed issue): Project `uv sync` selected an incompatible NumPy wheel for
  an isolated build and failed importing the same compiled module. This is the historical
  counterpart, not an open tracker for the tool preview.
- astral-sh/uv#5845 (merged pull request): Closed astral-sh/uv#5836 on August 7, 2024 by separating
  universal project lock state from platform-specific sync state. The fix describes precisely
  how a dependency shared by the runtime resolution and an sdist build can get a foreign wheel.
- astral-sh/uv#18937 (merged pull request): Introduced `tool-install-locks` on June 26, 2026,
  adding a universal solve followed by interpreter/platform-specific installation. It establishes
  the preview-only path but does not track or fix this failure.

## Search scope

Searched open and closed issues and open, closed-unmerged, and merged pull requests for the
preview flag, `numexpr`, the NumPy import error, the backend hook, and the reported wheel tags.
Broadened to wrong-platform wheels, isolated build requirements, and wheel compatibility, and
separately checked universal resolution, state reuse, and fixes around uv 0.13.9–0.13.13.
Followed candidate comments, linked fixes, and the preview's implementation history. Ruled out
astral-sh/uv#21608 and its proposed fixes astral-sh/uv#21653 and astral-sh/uv#22005: they concern
rejecting a valid build wheel against the wrong lockfile hash, not installing a foreign wheel.
The download in astral-sh/uv#15695 was for metadata only; astral-sh/uv#9836 was specific to
interpreter caching under Rosetta.
