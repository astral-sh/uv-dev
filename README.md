# field in pyproject.toml (renaming the folder alone will not update it)

**Issue** astral-sh/uv#24212

**Classification** enhancement

## Summary

The title mentions folder renaming. The issue body describes onboarding from pip. The reporter found it hard to tell when to use the top-level project commands and when to use `uv pip` to inspect an environment. They also had trouble choosing among `uv add -r requirements.txt`, `uv pip install -r requirements.txt`, and `uv sync`. They propose a short comparison table near the start of the docs and separate project and pip-compatible labels in `uv --help`. The body gives no folder-renaming scenario, command failure, affected version, or platform.

The closest precedents are the merged pip-to-project guide in astral-sh/uv#12382 and the closed pip-compatible command-table proposal in astral-sh/uv#18570. The new issue asks for a Getting Started reference that connects both workflows and clearer grouping in uv --help.

## Draft response

If you’re starting with a requirements file, use `uv init` if you don’t already have a project, then `uv add -r requirements.txt` to record the dependencies in `pyproject.toml` and sync the project environment. Use `uv sync` for dependencies the project already declares. `uv pip list` and `uv pip freeze` show what’s installed in the selected environment. `uv tree` shows the project dependency tree, and `uv export` exports the project lockfile.

A short table in Getting Started could make those choices easier to find, with matching project and pip-compatible labels in `uv --help`. The existing guide walks through the requirements import. [Migrating from pip to a uv project](https://docs.astral.sh/uv/guides/migration/pip-to-project/#importing-requirements-files)

## Classification

The title mentions folder renaming, and the body describes pip onboarding. The body requests a prominent command table and clearer top-level help. The reported command behavior matches the docs and help definitions. Existing migration work covers parts of the explanation, with no matching request for the combined onboarding changes.

## Related

- astral-sh/uv#18570 (closed) — docs: Add migration guides from pip, poetry, and pipenv. Proposed a command table for pip install, pip list, and pip freeze, mapping them to uv pip commands. It closed without merging and targeted the pip-compatible workflow. The new issue asks how to choose between that workflow and uv projects, and also requests changes to top-level help.
- astral-sh/uv#12382 (merged) — Add a migration guide from pip to uv projects. Added the existing pip-to-project guide, including requirements-file import with uv add -r and how project environments are synced. The guide sits under Guides → Migration. The new issue asks for a short comparison in Getting Started and similar guidance in CLI help.
- astral-sh/uv#6926 (open) — Guidance on project management. Reports similar confusion about when to use requirements files, virtual environments, and pyproject.toml. The reporter clarified that they want broader guidance on project-management practices and why to choose them. A maintainer pointed to astral-sh/uv#5200 and the pip interface docs.
- astral-sh/uv#5200 (open) — Write migration guides. Tracks migration guides across tools and links to the merged pip-to-project guide in astral-sh/uv#12382. Its scope is writing migration guides. The new proposal concerns a shorter command comparison and the organization of top-level help.
- astral-sh/uv#9219 (closed) — What's the difference between `uv pip install` and `uv add`. A maintainer answered the same command-choice question by distinguishing direct environment operations from managing declared project dependencies. The discussion resolved a support question. The new report proposes making that answer easier to find in the docs and CLI.

## Supporting evidence

- The Features page already has separate Projects and pip interface sections. The longer migration guide is listed under Guides → Migration in the navigation, separate from Getting Started. [Features](https://docs.astral.sh/uv/getting-started/features/) · [Documentation navigation](https://github.com/astral-sh/uv/blob/a5cf644bcab9580174a885a584dfa060b97ac1b9/mkdocs.yml#L182)
- The dependency docs show the exact `uv add -r requirements.txt` command. The CLI defines `uv add` as editing `pyproject.toml` and updating the lockfile and environment by default. The migration guide gives the initialization and import steps. [Importing dependencies](https://docs.astral.sh/uv/concepts/projects/dependencies/#importing-dependencies-from-requirements-files) · [CLI definition](https://github.com/astral-sh/uv/blob/a5cf644bcab9580174a885a584dfa060b97ac1b9/crates/uv-cli/src/lib.rs#L919) · [Migration guide](https://docs.astral.sh/uv/guides/migration/pip-to-project/#importing-requirements-files)
- The CLI defines `uv pip install`, `uv pip list`, and `uv pip freeze` as operations on an environment. Project `uv sync` updates the project environment using the lockfile, `uv tree` shows the project dependency tree, and `uv export` exports the lockfile. The `uv --help` snapshot lists the top-level project commands and the `pip` namespace under a single Commands heading. [Pip command definitions](https://github.com/astral-sh/uv/blob/a5cf644bcab9580174a885a584dfa060b97ac1b9/crates/uv-cli/src/lib.rs#L825) · [Project command definitions](https://github.com/astral-sh/uv/blob/a5cf644bcab9580174a885a584dfa060b97ac1b9/crates/uv-cli/src/lib.rs#L968) · [Help snapshot](https://github.com/astral-sh/uv/blob/a5cf644bcab9580174a885a584dfa060b97ac1b9/crates/uv/tests/it/help.rs#L182)

## Search scope

Searched open and closed issues and queried open, closed, and merged PRs using authenticated gh. Literal queries covered “coming from pip,” “cheat sheet,” project commands, uv --help, uv pip list and freeze, uv tree and export, uv add -r requirements.txt, and the folder-renaming title. Conceptual and fix searches covered migration guides, onboarding, command grouping, installed-package inventories, and requirements import. The CLI PR search omitted a known merged guide, so I supplemented it with GitHub PR search, commit history, and authenticated PR detail reads. Reviewed maintainer comments and followed migration and help references. Ruled out astral-sh/uv#18963, which requests a new top-level list command, astral-sh/uv#16382, which requests removing or hiding uv pip, and astral-sh/uv#5693, which groups options within subcommand help.
