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

## Verifying an environment

It is possible to install packages with conflicting requirements into an environment if installed in
multiple steps.

To check for conflicts or missing dependencies in the environment:

```console
$ uv pip check
```

Use `uv pip check --output-format json` to inspect compatibility diagnostics programmatically. The
report identifies the environment, target interpreter, and number of installed distributions. Each
diagnostic includes the package, the kind of incompatibility, and relevant details such as the
required dependency and its installed version. Dependency requirements include a structured source,
extras and a marker when present. Source URLs omit credentials, query strings, and fragments. Python
requirement diagnostics show the checked version, including overrides. Wheel diagnostics show the
mismatch, the target's preferred tag, and the recognized tags from the installed distribution. The
command exits with status 1 when it finds incompatibilities. The JSON format is experimental. Pass
`--preview-features json-output` to opt in.
