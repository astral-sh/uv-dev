# The package installer

## Installer metadata

uv stores installation metadata in each package's
[`.dist-info` directory](https://packaging.python.org/en/latest/specifications/recording-installed-packages/)
in `site-packages`. To skip writing installer metadata, set
[`UV_NO_INSTALLER_METADATA`](./environment.md#uv_no_installer_metadata) to `1`.

### `REQUESTED`

`REQUESTED` is an empty file listed in the package's `RECORD`. It marks a package as explicitly
requested.

`uv pip install` and `uv pip sync` write `REQUESTED` only for direct requirements. For example,
`uv pip install requests` marks only `requests`. Every requirement in a requirements file that
applies to the target environment counts as direct, including transitive dependencies listed by
`uv pip compile`. The same applies to each package selected from a `pylock.toml` file.

When syncing a project, uv marks each selected project and its direct dependencies, including
requirements from selected extras and dependency groups. Direct dependencies still count if the
project is virtual or skipped with `--no-install-project`.

For example, if workspace member `app` depends on `lib`, `uv sync --package app` marks `app` and
`lib`. With `uv sync --all-packages`, uv also marks `lib`'s direct dependencies. Dependencies of
an extra enabled only by another member are transitive.

During an exact sync, uv adds or removes `REQUESTED` and updates `RECORD` for packages that
remain installed. This applies to `uv sync`, `uv pip sync`, and `uv pip install --exact`.
Inexact syncs, such as `uv sync --inexact` and the default `uv pip install`, leave existing
markers unchanged. uv skips updates if `RECORD` is missing or if the metadata directory or
either file is a symbolic link.

Other installation workflows and older versions of uv mark every package they install.
