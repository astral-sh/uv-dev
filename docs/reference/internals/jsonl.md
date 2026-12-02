# JSONL output

Commands with `--output-format jsonl` write one JSON object per line to stdout. The format is
experimental. Pass `--preview-features jsonl` to silence the preview warning.

```console
$ uv sync --output-format jsonl --preview-features jsonl
```

A JSONL stream ends with one record of type `result`, including when command setup fails after
argument parsing. The result carries a numeric `protocol-version`, currently `1`. Its `data` payload
has the same schema as the command’s `--output-format json` report.

- A `completed` outcome includes the `exit-code` and the full report in `data`. For example,
  `uv pip check` completes with exit code 1 when it finds incompatible packages.
- A `failed` outcome includes the `exit-code` and an `error` with a machine-readable `kind` and a
  human-readable `message`. HTTP errors include `http-status`. If the command produced a partial
  report, it is available in `data`. Detailed diagnostics go to stderr.

For example, an unsatisfiable set of requirements produces the following terminal record.

```text
{"type":"result","protocol-version":1,"outcome":"failed","exit-code":1,"error":{"kind":"no-solution","message":"No solution found when resolving dependencies"}}
```

Use the process exit status to detect termination before the result arrives, such as a signal.
