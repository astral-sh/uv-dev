# Reviewing option precedence

Suppose a registry has both a wheel and a source archive for `idna`. The requirements file
forbids the wheel, and the command line requires one. Adding `UV_NO_BUILD=1` permits a build.

```text title="requirements.txt"
--no-binary idna
idna
```

| Command | Formats uv permits for `idna` |
| --- | --- |
| `uv pip install --only-binary idna -r requirements.txt` | Neither |
| `UV_NO_BUILD=1 uv pip install --only-binary idna -r requirements.txt` | Source only |

To explain the second row, you need to see two decisions together.

1. uv extends the CLI's build ban for `idna` with the environment's ban for all packages.
   The result says "all". It has lost the fact that the CLI named `idna`.
2. A named ban on one format overrides an all-package ban on the other. The requirements file
   names `idna` in a wheel ban, so uv can run its build backend.

In 0.14, [pip commands began consulting `UV_NO_BUILD`][build-env]. The
[proposal to keep named restrictions alongside global defaults][wheels] was deferred. Start with
`conflicting_named_bans` in `crates/uv-settings/tests/pip_resolution.rs`. Changing a rule
should change the permissions in the affected rows. To see whether the backend actually
runs, read `pip_build_default_absorbs_named_cli_ban` in
`crates/uv/tests/pip_install/pip_install.rs`.

## Where to read a diff

| If the diff changes… | Look for the decision in… |
| --- | --- |
| Which files uv reads and in what order | `FilesystemOptions::discover` in `uv-settings/src/lib.rs` |
| How two explicit values of a field combine | Its `#[combine(…)]` in `uv-settings/src/settings.rs` |
| How pip applies ordinary defaults | `PipOptionLayer::configured` in `uv-settings/src/pip.rs` |
| Whether uv consults an environment default | The command's settings resolver and its environment accessors |
| Which package-specific build restriction wins | `uv-configuration/src/build_options.rs` |

When two field values suffice, the rule is a Rust function. `Option::or` selects the first
explicit value, even `false`. `append` also inherits the lower-priority source's entries, even
if the higher-priority list is empty. This lets [CI add a registry][indexes] to the project's
search path. For certificate stores, the first file to specify trust roots makes the whole
decision. Adding roots from a second file could change who the client trusts.

To see who else uses a field's rule, search the schema for that field and `policy_from`. Also search
for `merge_<field>` to find callers that resolve it individually. For example,
`PipOptions.find_links` explicitly uses the rule for `ResolverInstallerSchema.find_links`. Changing
that rule affects both. It leaves namespace precedence unchanged. The pip command combines files
within each namespace and then applies `[pip]` over shared settings. A user's `[pip]` setting can
win over a project's shared setting. Project commands use the shared namespace for resolution.
Startup still validates both namespaces. An invalid `exclude-newer` in `[pip]`, for instance, can
fail a sync before the command reads its settings. See the
[rationale for keeping a separate namespace][pip].

Build restrictions are an exception to that namespace precedence.
**Each namespace contributes its own ban.** In a file with `no-build = true` and
`pip.no-build = false`, pip commands still prohibit builds. An explicit `--build` skips both
defaults. Review those decisions together in `PipFormatBan::select`,
`FormatRestrictions::resolve_legacy` and `bans_package_legacy`.

## Would another spelling give the same answer?

| Compare these inputs | Current behavior to account for in a review |
| --- | --- |
| With a file setting of `no-build = true`, pass `--build` or set `UV_NO_BUILD=0` | For `uv pip install`, both permit builds. For `uv sync`, only the CLI overrides the file. The project parser loses the explicit environment false. |
| Write a package followed by `:none:` in a pip CLI argument, a pip configuration list, or on two requirements lines | The CLI and configuration clear the list. In requirements, each line takes effect independently. |
| Put a reset in a lower-priority file | For a pip configuration list, uv interprets resets after appending. The reset can clear a higher-priority file's entry. |
| Supply a file with `-r`, with `-c`, or through a nested `-c` | An included `-r` contributes directives in place. The reader tracks requirements and constraints separately. A previous `-c` inclusion does not cause it to skip an `-r` for the same path. Command-line constraints contribute directives after requirements, then overrides contribute theirs. A nested `-c` contributes no format directives. |
| Disable upgrades with `pip.upgrade = false` or `--no-upgrade` | The file setting still honors a shared `upgrade-package` list. The CLI cancels that selection. |
| Set `UV_NO_SOURCES=false` when project configuration excludes sources | That argument reaches the resolver as a plain boolean, so the explicit opt-in is lost. The [source exclusion issue][sources] requires a change at the parsing boundary. |

For a consistency fix, put the equivalent spellings side by side. If you make a requirements
reset effective, for example, expect to change **both** directions of the package exception.
Clearing a global ban can permit a new build. It can also expose a named ban and make resolution
fail. The [include][includes] and [pip policy][policy] discussions cover these decisions.

## What else could a different winner change?

- **Diagnostics.** Try an invalid value in the source that should lose. An install that consults
    `UV_NO_BUILD` reports an invalid value before opening requirements. A command such as
    `uv pip tree` [skips the variable][capability]. Package-name lists such as `UV_NO_BUILD_PACKAGE`
    are validated at startup, even on commands without build flags. A build restriction in
    requirements can also suppress a Python version warning during compilation, even when the same
    CLI restriction would leave the warning in place.
- **Execution.** Changing permission to build can affect metadata generation. Check whether the
  backend is imported. For a remote script, distinguish settings used to fetch it from settings
  that become available when uv can read its metadata.
- **Subsequent commands.** Inspect emitted requirements, locks, and [tool receipts][receipts].
  When a stored value changes, try an existing installation and an older reader. Missing a receipt
  match can turn a request to run a private installation into a search by name on a public index.

The [optional CLI inputs][presence], [partial inheritance][inheritance], and [settings
consolidation][consolidation] changes each removed a different obstacle to reviewing precedence.
They let uv distinguish absence from a choice, combine partial configurations, and resolve common
arguments together. Use those properties to judge a new abstraction. If you have to reconstruct
discarded inputs at an installer call site to explain why a value won, find the earlier decision
that discarded them.

[build-env]: https://github.com/astral-sh/uv/pull/23794
[wheels]: https://github.com/astral-sh/uv/pull/23798
[indexes]: https://github.com/astral-sh/uv/issues/3541
[pip]: https://github.com/astral-sh/uv/issues/4250#issuecomment-2163340884
[sources]: https://github.com/astral-sh/uv/issues/23665
[includes]: https://github.com/astral-sh/uv/pull/23812
[policy]: https://github.com/astral-sh/uv/pull/23824
[capability]: https://github.com/astral-sh/uv/pull/23799
[receipts]: https://github.com/astral-sh/uv/pull/23875
[presence]: https://github.com/astral-sh/uv/pull/3045
[inheritance]: https://github.com/astral-sh/uv/pull/3462
[consolidation]: https://github.com/astral-sh/uv/pull/12138
