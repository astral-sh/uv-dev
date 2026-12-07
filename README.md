# tool-install-locks: build requirements of an sdist are installed from a wheel for another platform

Issue: astral-sh/uv#23593

Classification: bug

## Summary

On Linux x86_64, a fresh `uv tool install` with `tool-install-locks` installs NumPy's macOS
wheel into the isolated Linux build environment for `numexpr==2.14.2`. The build fails before
the tool can be installed. Omitting the preview feature selects the manylinux wheel and succeeds.
The reporter observed this on Ubuntu 26.04.1 LTS (WSL2) with managed CPython 3.15.2 and uv
0.13.9, 0.13.12, and 0.13.13. Triage independently reproduced it on Ubuntu 24.04.5 LTS with
uv 0.13.12 and the same Python version.

## Classification

Installing a macOS wheel into an isolated Linux build environment is incorrect. This is the
same failure class as the previously fixed project-sync bug, but on the tool-install preview
path. The reported versions do not establish when this path first became affected or that
project sync regressed. The related-issue search did not identify a separate open tracker.

## Reproduction

**Outcome: reproducible.** Tested with the installed `uv 0.13.12 (x86_64-unknown-linux-gnu)`
on Ubuntu 24.04.5 LTS x86_64 and uv-managed CPython 3.15.2. The two cold runs use the default
public package index, separate empty caches and tool directories, no user configuration, and
an unset `UV_PREVIEW_FEATURES`. On CPython 3.15, `numexpr==2.14.2` resolves to a source
distribution and requires NumPy both at runtime and in the isolated build.

```bash
scratch=$(mktemp -d)
uv_bin=$(command -v uv)
mkdir -p "$scratch"/{home,config,data,state,tmp,py,repro}
cd "$scratch/repro"

env -i PATH=/usr/bin:/bin HOME="$scratch/home" XDG_CONFIG_HOME="$scratch/config" \
    XDG_DATA_HOME="$scratch/data" XDG_STATE_HOME="$scratch/state" TMPDIR="$scratch/tmp" \
    UV_PYTHON_INSTALL_DIR="$scratch/py" UV_CACHE_DIR="$scratch/cache-python" \
    "$uv_bin" --no-config python install 3.15.2

run_install() {
    local arm="$scratch/$1" cache="$2"
    shift 2
    mkdir -p "$arm"/{home,config,data,state,tmp}
    env -i PATH=/usr/bin:/bin HOME="$arm/home" XDG_CONFIG_HOME="$arm/config" \
        XDG_DATA_HOME="$arm/data" XDG_STATE_HOME="$arm/state" TMPDIR="$arm/tmp" \
        UV_PYTHON_INSTALL_DIR="$scratch/py" UV_TOOL_DIR="$arm/tools" UV_TOOL_BIN_DIR="$arm/bin" \
        "$uv_bin" --no-config tool install --cache-dir "$cache" --managed-python \
        --python 3.15 --with 'numexpr==2.14.2' pycowsay -v "$@"
}

run_install preview "$scratch/preview/cache" --preview-features tool-install-locks
run_install control "$scratch/control/cache"
run_install warm "$scratch/control/cache" --preview-features tool-install-locks
```

- **Cold cache, preview enabled (exit 1):** After `Resolving build requirements`, uv selects
  `numpy-2.5.5-cp315-cp315-macosx_10_15_x86_64.whl` as compatible.
  `setuptools.build_meta.get_requires_for_build_wheel` fails importing NumPy and lists
  `_multiarray_umath.cpython-315-darwin.so` in the Linux build environment. This confirms the
  foreign wheel was installed into the build environment, not just read for metadata.
- **Cold cache, preview omitted (exit 0):** The build resolver selects
  `numpy-2.5.5-cp315-cp315-manylinux_2_27_x86_64.manylinux_2_28_x86_64.whl`, builds `numexpr`,
  and installs the `pycowsay` executable.
- **Warm control cache, preview enabled (exit 0):** With a fresh tool directory and the cache
  from the successful control, uv reuses the built `numexpr` wheel and does not resolve its
  build requirements. Both `numexpr` and NumPy import successfully in the installed tool
  environment. This confirms that a cached build masks the failure.

**Workaround:** Omit `--preview-features tool-install-locks` if a tool lockfile is not needed.

**Existing tests:** In `crates/uv/tests/tool/tool_install.rs`, `tool_install_locks_are_preview`
checks whether the flag writes a lockfile using a platform-independent wheel.
`tool_install_with_build_hashes` exercises isolated build requirements with and without the
preview, but uses a single `py3-none-any` build dependency wheel and checks hash enforcement.
Neither tests platform selection for a dependency shared by the runtime and an sdist build.

## Implementation lead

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
  `crates/uv-project-commands/src/sync.rs:527`). The preview logs show the same macOS wheel being
  selected in the universal solve and later in the isolated build solve, but the lookup that
  supplied the build wheel was not traced. State reuse remains a hypothesis, not a confirmed
  root cause.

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
