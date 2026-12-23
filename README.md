# uv run silently ignores PEP 723 inline script metadata in UTF-8 files with BOM

**Issue** astral-sh/uv#24213

**Classification** bug

## Summary

The reporter ran `uv run test.py` with uv 0.14.0 and Python 3.13.5 on Windows 10. The file starts with a UTF-8 byte-order mark (BOM) immediately followed by a PEP 723 block that declares `requires-python = ">=3.10"` and `intelhex==2.3.0`. In an environment without that package, uv runs the script without a metadata warning and Python reports `ModuleNotFoundError: No module named 'intelhex'`. The reporter confirmed that adding a blank line before the block works while keeping the BOM.

An open parser PR addresses a similar silent metadata skip when an invalid marker hides a later block. A historical issue and merged fix cover diagnostics for a block interrupted after its opener. No existing item covered a first-line opener after a UTF-8 BOM.

## Draft response

In uv 0.14.0, a UTF-8 BOM immediately before `# /// script` causes uv to treat the script as having no inline metadata. `uv run` then skips the script’s dependency setup, which explains the import error you reported. As a workaround, you can keep the BOM and add a blank line before `# /// script`.

## Classification

The uv 0.14.0 source and the checkout both reject the first-line `# /// script` marker after a UTF-8 BOM and return the same result as a script with no metadata. That skips the documented inline dependency setup. Earlier parser history contains the same check, and the related work covers different triggers.

## Related

- astral-sh/uv#22624 (open) — Skip invalid `# /// script` occurrences when locating PEP 723 metadata. This changes the same opening-tag search and reproduces the same silent dependency skip and import error when an earlier invalid marker hides a later valid block. Its patch keeps the line-start check that rejects a marker immediately after a UTF-8 BOM.
- astral-sh/uv#6700 (closed) — uv does not recognize dependencies declared in script. This also reported silently skipped script dependencies. Maintainers traced it to bare blank lines inside the comment block. uv had already recognized the opener in that case.
- astral-sh/uv#6704 (merged) — Error on unclosed script tags. This added a user-facing error for the interrupted block in astral-sh/uv#6700. It runs after uv recognizes the opening tag, so a BOM-rejected opener never reaches that diagnostic.

## Supporting evidence

- The release commit for uv 0.14.0 is `5fa93ac02c84eea0a6dd6eb672562b94d79a75a6`. `Pep723Script::read` passes the raw file bytes to `ScriptTag::parse`. The opening-tag check accepts byte offset 0 or a tag immediately preceded by CR or LF. The BOM bytes `EF BB BF` put the tag at offset 3, with `BF` immediately before it, so the function returns `Ok(None)` before TOML parsing. The checkout has the same check. [Released parser](https://github.com/astral-sh/uv/blob/5fa93ac02c84eea0a6dd6eb672562b94d79a75a6/crates/uv-scripts/src/lib.rs#L506-L522)
- For a local Python script, `uv run` passes that result through as absent metadata. The scripts guide describes automatic environment creation for dependencies declared in a recognized block. [Command dispatch](https://github.com/astral-sh/uv/blob/088beee13e32d7c6c15ec163c8df6bda1a120311/crates/uv-project-commands/src/run.rs#L1589-L1600) · [Scripts guide](https://docs.astral.sh/uv/guides/scripts/#declaring-script-dependencies)
- A byte-level check found that the opener passes the predicate at offset 0 without a BOM and after a newline with the BOM. Python's tokenizer detected both BOM inputs as `utf-8-sig`. The Windows command and package installation were not rerun. [Python tokenizer](https://github.com/python/cpython/blob/3.13/Lib/tokenize.py#L426-L430)

## Search scope

Searched open and closed issues for the exact import error, `# /// script`, and reports of skipped inline dependencies across packages and platforms. Separately searched for UTF-8 BOM, byte-order mark, `utf-8-sig`, and first-line parsing. GitHub’s PR search was rate-limited, so I used PR listings across open, closed, and merged states, parser history, and linked discussions. I ruled out astral-sh/uv#8317 and astral-sh/uv#9483 as invocation cases, astral-sh/uv#10918 and astral-sh/uv#20944 as closing-tag whitespace cases, and astral-sh/uv#23568 as BOM handling for `.python-version`.

The review also checked astral-sh/uv-dev#99 through the history of astral-sh/uv#18617. Like astral-sh/uv#22624, it skips misleading earlier matches and retains the same line-start requirement.
