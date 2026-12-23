# Improve error hint when uv add hits a self-dependency from pyproject.toml

Issue astral-sh/uv#24211

Classification **enhancement**

## Summary

Running `uv init` inside a directory named `requests` gives the project that name by default. A later `uv add requests` or `uv add -r requirements.txt` with `requests` in the file fails because the dependency name matches the project name. The updated GitHub report supplies the same diagnostic with `test1` as the matching name. The diagnostic identifies the collision and suggests renaming the project. It leaves the file and field implicit.

## Draft response

By default, `uv init` uses the directory name for the project name in `pyproject.toml`. When that name is `requests`, both `uv add requests` and `uv add -r requirements.txt` see the matching requirement as a dependency on your own project. To add the PyPI package, change `name` under `[project]` to something distinct, such as `requests-example`, then rerun `uv add`. For a fresh project, you can use `uv init --name requests-example`.

The current hint suggests renaming the project. It would be clearer if it pointed directly to `[project].name` in `pyproject.toml`.

## Classification

The updated report shows the intended rejection of a regular dependency whose name matches the project. The current diagnostic identifies the collision and recommends renaming. The improvement is to tell users where to make that change, in `[project].name` in `pyproject.toml`. The earlier issue addressed silent acceptance and its fix is still present.

## Related

- astral-sh/uv#7731 (closed) — Depedency with the same name as the project doesn't error. Reports the same collision after `uv init ruff` followed by `uv add ruff`. At the time, uv silently accepted the self-dependency. Maintainers discussed a dedicated error, which astral-sh/uv#7766 added.
- astral-sh/uv#7766 (merged) — Reject self-dependencies in `uv add`. Shipped in uv 0.4.18. Added the direct name-match check and the advice to rename a project that shadows a third-party package. The error still leaves the user to find the setting to edit.
- astral-sh/uv#7943 (merged) — Allow self-depedencies in the `dev` section. Shipped in uv 0.4.19. Restricted the check to regular project dependencies and added the `--dev` and `--optional` wording shown in the report.
- astral-sh/uv#7329 (closed) — Project's name interferes with resolution logic. Maintainers discussed a clearer hint for a project name that shadows a third-party package. In that case `uv add dagster-webserver` reached the resolver, where a transitive dependency on `dagster` collided with the local project name.
- astral-sh/uv#7505 (merged) — Provide resolution hints in case of possible local name conflicts. Shipped in uv 0.4.14 and closed astral-sh/uv#7329. Added a rename hint to resolver failures involving a transitive dependency. The direct name check in this report runs before dependency solving.

## Supporting evidence

- `crates/uv-project-commands/src/init.rs:136` derives the default name from the directory. The initializer writes it into `[project]` in `pyproject.toml` at `crates/uv-project-commands/src/init.rs:932`.
- `crates/uv/src/lib.rs:2537` collects both direct package arguments and requirements-file inputs for `uv add`. At `crates/uv-project-commands/src/add.rs:547`, the command rejects a regular dependency whose normalized name matches the project before it edits the project file or solves the dependency graph.
- The `add_self` snapshot in `crates/uv/tests/project/edit.rs:11967` shows the same diagnostic with `anyio`. The GitHub report provides the error text and leaves the uv version unspecified. The source and existing snapshot establish the behavior in this checkout.

## Search coverage

Searched open and closed astral-sh/uv issues and open, closed, and merged PRs with `gh`. Looked for `uv add requests`, `uv add -r requirements.txt`, `test1`, the name-match and self-dependency error fragments, and the rename wording. Broadened to directory-derived project names, package shadowing, and diagnostics without the example package names. Followed issue comments, linked fixes, commit searches, patches, and release notes. Ruled out astral-sh/uv#9716 and astral-sh/uv#21845 because they change resolver errors for incompatible self-dependency versions. Astral-sh/uv#11858 and astral-sh/uv#16582 cover missing project metadata and invalid editable paths, respectively.
