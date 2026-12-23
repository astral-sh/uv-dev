# Love and Hate of uv

Issue astral-sh/uv#24208

Classification **enhancement**

## Summary

The reporter asks for consistent `TOOL OBJECT COMMAND PARAMETERS` syntax or explicit verbs for operations that make changes. They expected `uv venv list --help` to describe environment listing and cite `uv venv list` creating a directory named `list` as the practical consequence. They also ask how to make sense of the mix of project commands and namespaces in top-level help. The report includes a Windows-style help header and does not specify a uv version.

astral-sh/uv#9805 tracks virtual environment listing. astral-sh/uv#1674 explains why `uv venv` creates an environment directly, and astral-sh/uv#5702 and astral-sh/uv#5830 cover the existing help order. `uv venv create` also came up in the `uv pip` naming discussion at astral-sh/uv#1657.

## Draft response

`uv venv` is the environment creation command, so `uv venv list` treats `list` as the destination directory. Adding `--help` shows the creation command’s usage without creating an environment. The request for a read-only list of virtual environments is tracked in astral-sh/uv#9805.

Commands such as `uv add` and `uv sync` act on the current project. `uv python` and `uv tool` group commands for Python installations and tools. The top-level help displays these in one list. For a task-based view of the commands, see the [Features guide](https://docs.astral.sh/uv/getting-started/features/).

If you’d like to pursue explicit creation syntax, a focused proposal for how it would work alongside existing uses of `uv venv <path>` would give us a concrete change to discuss.

## Classification

The main request is for consistent object-first syntax or explicit verbs for operations that make changes. The source and documentation agree that `uv venv` accepts a destination path and that `--help` displays creation help. astral-sh/uv#9805 covers the concrete listing example. The broader command-design proposal extends beyond that feature. Requiring an explicit verb would affect callers that use the existing positional path syntax.

## Maintainer assessment

A maintainer asked whether the reporter was proposing a full conversion to object-first commands and considered that scope unrealistic. They cited the breaking change for existing users and the friction for users coming from other packaging tools with familiar verb-first commands. The maintainer suggested a personal wrapper that translates the preferred syntax into existing commands as a workaround. The assessment concerns a wholesale redesign. Virtual environment listing remains tracked in astral-sh/uv#9805.

A maintainer explained that top-level project commands leave the project implicit because a `uv project` prefix would add verbosity to common workflows with little benefit. They also tied the positional destination in `uv venv` to compatibility with `python -m venv` and `virtualenv`. In their example, `python -m venv list` creates a virtual environment in a directory named `list`.

## Related

- astral-sh/uv#9805 (issue, open) — Add uv venv list. Tracks the exact read-only command the reporter expected, with a proposal to enumerate and switch between virtual environments. It addresses environment listing within the broader command-design feedback.
- astral-sh/uv#1674 (issue, closed) — ui-consistency:  should subcommands  with no argument show help by default?. Reports accidentally creating an environment while trying to discover the command's options. A maintainer explained that bare `uv venv` intentionally creates an environment without requiring a name. This report supplies `list` as a positional path.
- astral-sh/uv#5702 (issue, closed) — Improve ordering of top-level commands. Discussed grouping project, standalone, and internal commands in top-level help. Maintainers opted for ordering the commands in a single list, which addresses the help-discoverability part of the report.
- astral-sh/uv#5830 (pull request, merged) — Improve display order of top-level commands. Implemented the ordering from astral-sh/uv#5702 by reordering command declarations and updating the help snapshots and CLI reference. Its scope was help presentation.
- astral-sh/uv#1657 (issue, closed) — Change the name of `uv pip`. Commenters proposed `uv venv create` and an environment namespace. The maintainer discussion explained the distinction between the top-level workflow and the pip-compatible interface, and the issue was closed with the `uv pip` name retained.

## Supporting evidence

- `Commands` flattens the project subcommands into the top level and declares `venv` as a creation command. `VenvArgs` accepts a positional directory path. The entry point handles parser output such as `--help` before dispatch, and the creation path passes the chosen location to the virtual environment creator. [Command declarations](https://github.com/astral-sh/uv/blob/1bd308f6848f211c09685ee8dbc4475e12c3d0e9/crates/uv-cli/src/lib.rs#L358), [positional path](https://github.com/astral-sh/uv/blob/1bd308f6848f211c09685ee8dbc4475e12c3d0e9/crates/uv-cli/src/lib.rs#L2764), [parser entry point](https://github.com/astral-sh/uv/blob/1bd308f6848f211c09685ee8dbc4475e12c3d0e9/crates/uv/src/lib.rs#L3072), [creation code](https://github.com/astral-sh/uv/blob/1bd308f6848f211c09685ee8dbc4475e12c3d0e9/crates/uv/src/commands/venv.rs#L274)
- The top-level help snapshot shows one command list. The Features guide groups commands by workflow and documents `uv venv` as the replacement for `venv` and `virtualenv`. The environments guide shows how the positional path selects the destination. [Help snapshot](https://github.com/astral-sh/uv/blob/1bd308f6848f211c09685ee8dbc4475e12c3d0e9/crates/uv/tests/it/help.rs#L99), [Features guide](https://docs.astral.sh/uv/getting-started/features/), [Using Python environments](https://docs.astral.sh/uv/pip/environments/#creating-a-virtual-environment)

## Search scope

Searched open and closed issues for the literal commands `uv venv list`, `uv venv list --help`, `uv venv create`, and the object-first syntax proposal. Conceptual searches covered `conda env list`, positional paths, accidental creation, namespaces, and top-level help ordering and grouping. Pull request search omitted a known merge, so I also searched the complete open, closed, and merged pull request title lists using authenticated `gh` and inspected linked changes. Ruled out astral-sh/uv#1459, which fixed bullet formatting in `--python` help, and astral-sh/uv#18214, which moved project environments into the cache. The broad rollout tracker astral-sh/uv#2917 concerned the original project workflow.
