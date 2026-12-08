# The package installer

## Installer metadata

uv stores installation metadata in each package's
[`.dist-info` directory](https://packaging.python.org/en/latest/specifications/recording-installed-packages/)
in `site-packages`. To skip writing installer metadata, set
[`UV_NO_INSTALLER_METADATA`](./environment.md#uv_no_installer_metadata) to `1`.

### `REQUESTED`

`REQUESTED` is an empty file listed in the package's `RECORD`. It indicates that the package
was explicitly requested when it was installed. If uv reuses an installed package, it leaves
the marker unchanged.

`uv pip install` and `uv pip sync` write `REQUESTED` only for direct requirements. For example,
`uv pip install requests` marks only `requests`. Every requirement in a requirements file that
applies to the target environment counts as direct, including transitive dependencies listed by
`uv pip compile`.

Other uv commands and older versions of `uv pip` mark every package they install.
