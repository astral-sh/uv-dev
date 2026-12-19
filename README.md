# `package = false` is silently ignored for local wheels and source distributions

Issue astral-sh/uv#24125

Classification **bug**

## Summary

The report describes `[tool.uv.sources]` entries such as `foo = { path = "foo-1.0.0-py3-none-any.whl", package = false }`. For a local wheel or source distribution, uv accepts the option, emits no diagnostic, and still treats the dependency as installable. For the same file with `package = true`, uv reports that the source must be a local directory. This affects project dependency resolution and installation, including `uv lock` and `uv sync`. The report gives no uv version or platform.

The original override and its follow-ups explain directory packaging and virtual dependency semantics. No existing issue or pull request was found that tracks the silent no-op for local wheels and sdists.

## Draft response

For your wheel example, uv accepts `package = false` and still treats the wheel as installable. Local source distributions behave the same way. The override works for project directories, and `package = true` already gives an error for archive files. A warning would make the ignored setting visible while keeping current installs working. We can then decide whether to reject the setting or give archive sources virtual dependency semantics.

## Classification

The local file branch accepts `package = false` and silently treats the wheel or sdist as a normal installable dependency. It already rejects `package = true`. The silent no-op is a correctness bug even if archive virtualization remains unsupported. The original implementation had the same behavior, and the later directory-default change left it in place.

Giving `package = false` virtual dependency semantics would skip installation of the archive itself while retaining its dependencies. That would change the installed environment for projects that already set the option on files. A warning can surface the current behavior before deciding between archive support and an error.

## Related

- astral-sh/uv#12014 (merged pull request). Introduced the per-source override in uv 0.6.5. Its diff applies the virtual flag to directory sources and introduces the same archive behavior reported here. It rejects `package = true` on files and leaves `package = false` with no effect.
- astral-sh/uv#11998 (closed issue). Prompted astral-sh/uv#12014. A maintainer confirmed that the vendored dependency was a local project directory whose own `[tool.uv] package = false` made it virtual. The reporter needed to force installation of that directory.
- astral-sh/uv#14413 (merged pull request). Closed astral-sh/uv#12015 in uv 0.8.0 by defaulting project directories to installable packages even without a build system. The diff changes directory defaults and leaves explicit archive overrides as they were.
- astral-sh/uv#18346 (merged pull request). Clarified the default for path dependencies and what virtual dependencies do. Its examples use directories, while the prose refers to path sources generally, a category the docs also use for wheel and sdist files. The change was documentation only.

## Supporting evidence

- The `Source::Path` deserializer keeps the optional `package` value in `crates/uv-workspace/src/pyproject.rs`. In `crates/uv-distribution/src/metadata/lowering.rs`, `path_source` uses it to set the virtual flag for a local directory. The local file branch returns `PackagedFile` for `Some(true)` and constructs the same `RequirementSource::Path` for `Some(false)` and `None`. Wheel and sdist extensions both take that file branch.
- The existing `sync_override_package` test in `crates/uv/tests/sync/sync.rs` exercises the override on a local project directory and shows that `package = false` removes the dependency itself during sync. The archive finding was verified by reading the source and historical diffs. No runtime reproduction was run.
- The virtual dependencies section in `docs/concepts/projects/dependencies.md` explains that a virtual dependency's own dependencies are installed and uses a project directory in both examples. The path sources section also lists `.whl` and source distribution files as valid paths, so a directory-only scope for the override would benefit from explicit wording.

## Search scope

Searched astral-sh/uv issues and pull requests across states for `[tool.uv.sources]`, both `package` values, wheels and sdists separately, and the directory-only error. Conceptual queries covered virtual dependencies, installing only dependencies, and ignored options. Fix searches covered warnings, validation, and path-source packaging defaults. Pull request keyword searches missed known matches, so I checked PR listings, commit and file history, release notes, and linked discussions. Ruled out astral-sh/uv#12352 because it concerns explicit `uv build`, and astral-sh/uv#22932 and astral-sh/uv#22937 because they concern dynamic versions of already-virtual workspace projects.
