# JSONL output

Commands with `--output-format jsonl` write one JSON object per line to stdout. The format is
experimental. Pass `--preview-features jsonl` to silence the preview warning.

```console
$ uv sync --output-format jsonl --preview-features jsonl
```

Progress records have a `type` of `progress`, a `protocol-version` of `1`, a `phase`, and a `status`
of `started`, `updated`, `completed`, or `failed`. A short operation can finish without an
intermediate `updated` record. Use `--no-progress` to request only the result.

The `subject` identifies the object a record describes. A package subject has `kind` set to
`package`, a normalized `name`, a `version` when known, and a `url` for a direct reference. For
example, all phases that process the registry package `iniconfig==2.0.0` identify it as
`{"kind":"package","name":"iniconfig","version":"2.0.0"}`. Other subjects identify a source by
`url`, a repository by `url` and `revision`, a Python installation by `key`, `implementation`, and
`version`, a binary by `name` and `version`, or an artifact by `filename`. Phase summaries can omit
`subject`. Subject URLs omit credentials, query strings, and fragments.

Use `id` to associate records from concurrent operations such as package downloads. Each `id`
identifies one attempt in the current process. A restarted download has a new `id`. The `unit`
applies to both `completed` and `total`. For a transfer, `completed` counts `bytes` transferred in
the current attempt and `total` gives the expected size when known. Preparation, installation, and
auditing count `packages`. An audit update identifies the package whose query just finished.
Resolution can give the total number of input `requirements` at the start. Its updates identify
candidates as the resolver explores them.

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
