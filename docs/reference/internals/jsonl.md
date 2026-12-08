# JSONL output

Commands with `--output-format jsonl` write one JSON object per line to stdout. The format is
experimental. Pass `--preview-features jsonl` to silence the preview warning.

```console
$ uv sync --output-format jsonl --preview-features jsonl
```

A JSONL stream ends with one record of type `result`, including when command setup fails after
argument parsing. The `command` field identifies the subcommand, such as `sync` or `tool list`. The
numeric `protocol_version` (currently `1`) describes the stream and result envelope.
`producer.version` identifies the uv release, and `producer.commit` gives the full Git revision when
available at build time. The `data` payload has the same schema as the command’s
`--output-format json` report in that build.

- A `completed` outcome includes the `exit_code` and the full report in `data`. For example,
  `uv pip check` completes with exit code 1 when it finds incompatible packages.
- A `failed` outcome includes the `exit_code` and an `error` with a machine-readable `kind` and a
  human-readable `message`. HTTP errors include `http_status`. If the command produced a partial
  report, it is available in `data`. Detailed diagnostics go to stderr.

When uv identifies a more specific cause, `error.reason.kind` describes it. For example, selecting a
missing dependency group produces a reason with `kind` set to `missing-dependency-group` and `name`
set to the normalized group name. A configuration error can carry the `document` type and a `span`
with zero-based byte offsets (`start` inclusive, `end` exclusive) in the TOML.

A failed request can identify its `package` and `origin` (HTTP scheme, host, and non-default port).
The error summary omits URL credentials, paths, query strings, fragments, and raw setting values.
Use the structured fields for decisions and the `message` for display.

For example, an unsatisfiable set of requirements produces the following terminal record.

```text
{"type":"result","protocol_version":1,"command":"sync","producer":{"version":"0.13.12"},"outcome":"failed","exit_code":1,"error":{"kind":"no-solution","message":"No solution found when resolving dependencies"}}
```

For a single JSON object that describes either success or failure, use `--output-format jsonl` with
`--no-progress`. Ordinary `--output-format json` can leave stdout empty on a setup error.

```console
$ uv sync --output-format jsonl --no-progress --preview-features jsonl
```

Expect exactly one final result and compare its `exit_code` with the process exit status. Argument
parsing errors and signals can terminate uv before it writes a result. `-qq` suppresses output.
