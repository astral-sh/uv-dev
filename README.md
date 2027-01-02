# Show which version would be installed with `uv python install ...` before installing

**Issue** astral-sh/uv#24255

**Classification** enhancement

## Summary

The reporter wants `uv python install 3` to reveal the exact managed Python distribution it would choose before downloading or installing it. They suggest `uv python show 3`, an install dry run, or extending `uv python list` or `uv python find` to show installed matches and rank downloadable matches in the installer’s order. `pyenv latest -k` is the comparison. `cpython-3.15.3-linux-x86_64-gnu` is an illustrative identifier.

The closest discussions cover predicting which installed interpreter uv would run, seeing matching downloads, and reporting what happened during an install. No earlier request for a pre-install preview of the managed distribution surfaced.

## Draft response

`uv python list 3 --only-downloads` shows matching downloadable builds. To see matching managed installations, use `uv python list 3 --managed-python --only-installed`. The first download listed can differ from what `uv python install 3` would choose, and a matching managed interpreter can satisfy the request without a download. A dry run would be a new feature. The next design step is to agree on how it should report the exact build it would download or the installation it would reuse.

## Classification

The report requests a new read-only way to see the result of managed-Python install selection, including the exact distribution uv would download or the installed interpreter it would reuse. The report gives no example of an incorrect selection.

## Proposed CLI behavior

A prospective contributor proposed `uv python install 3 --dry-run`, modeled on `uv pip install --dry-run`. Their example reports separate counts for versions uv would download and install, followed by a `+` entry with the exact managed build identifier. The `dry_run_install` snapshot in `crates/uv/tests/pip_install/pip_install.rs` confirms that the package command uses this output pattern.

The example covers a request that needs a download. The proposal is awaiting maintainer feedback, including how the preview should report a request already satisfied by a managed installation.

## Related

- astral-sh/uv#9847 (closed issue) — UX: hard to tell which python uv will use. The reporter wanted to preview which already-installed interpreter `uv run` would use. A maintainer pointed to `uv python find`, explained that `uv python list` is sorted by version, and the reporter confirmed that discovery solved their case. This issue asks which distribution a managed install would download.
- astral-sh/uv#22184 (open issue) — Python 3.14.8 missing from `uv python list` on x86_64 macOS with `python-downloads = "manual"`. The same `uv python install 3` command reused an existing 3.14.7 installation while `uv python list --only-downloads` showed 3.14.8. The maintainer confirmed the list flag opts into showing available downloads. That discussion is about catalog visibility under `python-downloads = "manual"`.
- astral-sh/uv#11551 (open issue) — UX: `uv python install` silently skips requests depending on what I already have installed. The discussion distinguishes the debug message for an existing installation from the `Found download` message during an actual install. It tracks messaging for requests that were already satisfied when install ran.
- astral-sh/uv#12375 (merged pull request) — Add support for Python version requests in `uv python list`. Added the request filter used by `uv python list 3` for installed interpreters and download candidates. The filter can show several matches for the same request.
- astral-sh/uv#8062 (merged pull request) — Add `--show-urls` and `--only-downloads` to `uv python list`. Added the downloads-only view, originally for preparing mirrors. It exposes candidate build identifiers and optional URLs without applying the installer's already-satisfied check.
- astral-sh/uv#13721 (merged pull request) — Only show the first match per platform (and architecture) by default in `uv python list`. Changed which platform and architecture candidates the list displays by default. Its first-match behavior applies to grouped catalog entries. The installer separately selects a build for a request.

## Supporting evidence

- `crates/uv-cli/src/lib.rs` defines `PythonInstallArgs` without a dry-run option. `PythonListArgs` takes a request and supports both `--only-downloads` and `--only-installed`. `docs/concepts/python-versions.md` describes `list` as a catalog of installed and available interpreters.
- `crates/uv-python-commands/src/list.rs` includes prereleases in the download listing and sorts and groups catalog entries. `crates/uv-python-commands/src/find.rs` discovers an existing interpreter and can print its version.
- `crates/uv-python-commands/src/install.rs` resolves the request against the host and managed download catalog, checks for an existing managed match, and fetches the selected distribution for an unsatisfied request. `crates/uv-python-managed/src/downloads.rs` tries the normal match before falling back to prereleases. The installer can therefore choose a different build from the first listed download or skip downloading entirely.

## Search scope

Searched open and closed astral-sh/uv issues and open, closed, and merged pull requests with authenticated `gh`. Literal searches covered `uv python install 3`, `uv python show`, `--dry` and `--dry-run`, `pyenv latest -k`, and `cpython-3.15.3-linux-x86_64-gnu`. Conceptual searches covered exact-build previews without downloading, request filtering, candidate priority, installed interpreter discovery, and already-satisfied requests. Indexed PR searches returned empty results even for known changes, so I searched 14,337 repository PR titles across all three states, searched merged commit messages for fixes and CLI additions, and followed references from candidate discussions. Ruled out astral-sh/uv#21274 (declarative latest-version selection), astral-sh/uv#12184 and its fix astral-sh/uv#12194 (unexpected prerelease selection), astral-sh/uv#19788 (catalog release timing despite the same example build identifier), and astral-sh/uv#23886 (an experimental macOS linker feature).
