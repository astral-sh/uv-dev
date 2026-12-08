# Inspecting environments

## Listing installed packages

To list all the packages in the environment:

```console
$ uv pip list
```

To list the packages in a JSON format:

```console
$ uv pip list --format json
```

To list all the packages in the environment in a `requirements.txt` format:

```console
$ uv pip freeze
```

## Inspecting a package

To show information about an installed package, e.g., `numpy`:

```console
$ uv pip show numpy
```

Multiple packages can be inspected at once.

To check whether `uv pip` installed a package as an explicit requirement, look for `REQUESTED` in its
`.dist-info` directory.

```console
$ uv pip show --files requests
```

By default, `uv pip install requests` writes `REQUESTED` for `requests` only. When you run
`uv pip install -r requirements.txt` or `uv pip sync requirements.txt`, uv treats every requirement
in the file that applies to the current environment as explicit. This includes transitive
dependencies listed in the output of `uv pip compile`.

The marker reflects how the package was last installed. If uv reuses an installed package, it
leaves the marker unchanged. Older versions of uv also wrote `REQUESTED` for transitive
dependencies.

## Verifying an environment

It is possible to install packages with conflicting requirements into an environment if installed in
multiple steps.

To check for conflicts or missing dependencies in the environment:

```console
$ uv pip check
```
