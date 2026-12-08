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

`uv pip sync` and `uv pip install --exact` also add or remove `REQUESTED` for packages that
remain installed, updating `RECORD` without reinstalling the packages. By default,
`uv pip install` leaves those packages' markers unchanged. uv skips updates if `RECORD`
is missing or if the metadata directory or either file is a symbolic link.

Other uv commands and older versions of `uv pip` mark every package they install.
