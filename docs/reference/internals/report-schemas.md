# Report schemas

Each file describes the output of one uv command using JSON Schema Draft 2020-12. The JSON schema
validates the entire document written to stdout. The JSONL schema validates each record in the
[stream](jsonl.md), including progress and the final result. All references resolve within the
downloaded file.

Select the format with `--output-format json` or `--output-format jsonl`. Pass
`--preview-features jsonl` to silence the preview warning for JSONL. For automation, use the schema
from the same uv release as the executable, since preview reports can change between releases.

| Command                 | JSON                                 | JSONL                                      |
| ----------------------- | ------------------------------------ | ------------------------------------------ |
| `uv audit`              | [Report](audit.schema.json)          | [Record](audit.jsonl.schema.json)          |
| `uv lock`               | [Report](lock.schema.json)           | [Record](lock.jsonl.schema.json)           |
| `uv workspace metadata` | [Report](metadata.schema.json)       | [Record](metadata.jsonl.schema.json)       |
| `uv pip check`          | [Report](pip-check.schema.json)      | [Record](pip-check.jsonl.schema.json)      |
| `uv python list`        | [Report](python-list.schema.json)    | [Record](python-list.jsonl.schema.json)    |
| `uv python upgrade`     | [Report](python-upgrade.schema.json) | [Record](python-upgrade.jsonl.schema.json) |
| `uv self version`       | [Report](self-version.schema.json)   | [Record](self-version.jsonl.schema.json)   |
| `uv sync`               | [Report](sync.schema.json)           | [Record](sync.jsonl.schema.json)           |
| `uv tool audit`         | [Report](tool-audit.schema.json)     | [Record](tool-audit.jsonl.schema.json)     |
| `uv tool list`          | [Report](tool-list.schema.json)      | [Record](tool-list.jsonl.schema.json)      |
| `uv version`            | [Report](version.schema.json)        | [Record](version.jsonl.schema.json)        |

The [progress schema](jsonl-progress.schema.json) describes the common event format. Each command's
record schema includes the phases it can emit. For example, `uv python upgrade` can report download
and extraction progress. `uv self version` emits only a terminal result.

## Commands with JSON output only

| Command                               | Schema                                          |
| ------------------------------------- | ----------------------------------------------- |
| `uv pip install --output-format json` | [Installation report](pip-install.schema.json)  |
| `uv pip sync --output-format json`    | [Installation report](pip-sync.schema.json)     |
| `uv pip list --format json`           | [Installed distributions](pip-list.schema.json) |
| `uv tree --format json`               | [Dependency graph](tree.schema.json)            |

## External formats

- `uv export --format cyclonedx1.5` writes a bill of materials using
  [CycloneDX 1.5](https://cyclonedx.org/schema/bom-1.5.schema.json).
- `uv audit --output-format sarif` and `uv tool audit --output-format sarif` write findings using
  [SARIF 2.1.0](https://docs.oasis-open.org/sarif/sarif/v2.1.0/os/schemas/sarif-schema-2.1.0.json).

## Versions and compatibility

The catalog links to the schemas for this documentation build. To pin a schema for an official uv
build, use the source commit in the JSONL result's `producer.commit`, or the release tag in
`producer.version` if the build omits Git metadata. When archiving a JSON report or a stream that
might be interrupted, save the build information from the same executable alongside the output. For
example, in a project directory, save a lock report and fetch its schema using `jq` and `curl`.

```sh
uv self version --output-format json > producer.json
uv lock --dry-run --output-format json > lock.json
ref=$(jq -er '.commit_info.commit_hash // .version' producer.json)
curl --fail --location \
  "https://raw.githubusercontent.com/astral-sh/uv/$ref/docs/reference/internals/lock.schema.json" \
  --output lock.schema.json
```

For a local build, use the corresponding file from `docs/reference/internals/` in the source
checkout. Store the file alongside your consumer so validation works offline.

Register each schema by its [tag URI](https://www.rfc-editor.org/rfc/rfc4151) in `$id`. The URI
contains the schema name and a SHA-256 digest of the standalone document, including descriptions and
definitions. Consumers can compare identifiers and register each distinct schema once.

To reproduce the digest, parse the document with exact integers, omit its top-level `$id` and
serialize compact UTF-8 JSON. Sort object keys recursively by Unicode code point, retain array order
and emit integers in decimal. The generated schemas contain only integer numeric literals, including
bounds such as `18446744073709551615`. The following Python example uses the same string escaping as
the generator.

```sh
python3 - <<'PY'
import hashlib
import json
from pathlib import Path

schema = json.loads(Path("lock.schema.json").read_bytes())
identifier = schema.pop("$id")
content = json.dumps(schema, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
digest = hashlib.sha256(content.encode("utf-8")).hexdigest()
if identifier != f"tag:astral.sh,2026:uv/schema/lock/sha256/{digest}":
    raise SystemExit("Schema identifier does not match its contents")
PY
```

JSONL's `protocol_version` identifies the record envelope. During preview, two builds with the same
protocol version can have different schemas. The final record's `data` uses the command's JSON
format. A `schema.version` of `preview` in that payload indicates an evolving format.
`uv workspace metadata --output-version preview` requests that format and rejects unsupported
versions. Established commands have their own shapes. For example, `uv python list` returns an
array, and the version queries return objects with no `schema.version`.

The schemas describe what the producer emits. In each object `required` lists the fields clients can
depend on for that variant. A nullable field can carry an explicit `null`. An optional field can be
absent. Treat paths and node IDs according to the command's documentation, including the
[workspace metadata reference](metadata.md). When supporting multiple uv releases, check the
protocol version, use the corresponding payload schema, and handle unfamiliar variants explicitly.
Rely on array order only when the command specifies one.

uv report keys use `snake_case`, as in `dry_run` in lock, sync and pip installation reports. New
discriminant values use kebab-case, such as `version-changed` in a lockfile reason. The workspace
graph retains its documented node and conflict variants. Recorded package origins follow the
[direct URL specification](https://packaging.python.org/en/latest/specifications/direct-url-data-structure/).

## Requirement objects

Lockfile differences, dependency diagnostics from `uv pip check`, and installed tool requirements
use a normalized package `name` with optional `extras`, `groups` and `marker`. Read `source.kind` to
interpret the source. Registry requirements carry a PEP 440 `specifier`, including the empty string
for an unconstrained version. A Git source identifies the requested reference and, when known, its
resolved commit. Directory sources include their `editable` and `virtual` modes. Sources of kind
`path` or `directory` include exactly one location. A tool’s `editable_project_location` uses the
same `path` or `url` representation for the installed project. Typically, `path` gives the resolved
filesystem path. When a `file:` declaration includes a query that becomes part of the filename,
`url` gives the resolved address with the query removed. A literal `?` in a bare path or an encoded
`%3F` in a `file:` URL remains part of the reported path. The placeholder `file:///***` indicates a
location whose filename incorporates credentials or whose cached metadata lacks the original
declaration. Lockfiles and tool receipts can store the sanitized URL alongside the path. For a
lockfile or receipt with only a path, the report shows the physical filename.

A registry source can include a `scope` identifying the `package` and, when present, the `extra` or
`group` that selects the index.

In a lockfile difference, `expected` describes the requested inputs and `actual` describes the
inputs recorded in the lockfile. Build constraints also carry their `hashes`. Requirement URLs omit
credentials, query strings and fragments. Two URLs that differ only in those components can produce
the same reported value.

## Relationships between fields

In `uv audit` and each `uv tool audit` entry, `summary.vulnerabilities` and
`summary.adverse_statuses` count the entries in their respective arrays. The schemas check whether
the count is zero when the array is empty and positive when it has entries. To verify the exact
counts, compare them with the array lengths after validation.

An installed distribution's archive origin may contain the deprecated `hash` field. uv retains the
recorded algorithm spelling, including aliases such as `sha3-256`, and accepts hexadecimal digits in
either case. The
[PyPA schema](https://packaging.python.org/en/latest/specifications/direct-url-data-structure/#json-schema)
for `hash` uses a narrower pattern with word characters for the algorithm and lowercase hex for the
digest. When `hashes` is also present, uv requires its entry for that algorithm to represent the
same digest. Consumers validating third-party reports can compare the two digests after decoding
them as hexadecimal.

## Validate a report

Save the [schema for `uv self version`](self-version.schema.json) as `self-version.schema.json`.
Generate the report and validate it with Python's `jsonschema` package.

```sh
uv self version --output-format json > version.json
uv run --no-project --with jsonschema python - <<'PY'
import json
from pathlib import Path

from jsonschema import Draft202012Validator

schema = json.loads(Path("self-version.schema.json").read_text())
report = json.loads(Path("version.json").read_text())
Draft202012Validator(schema).validate(report)
PY
```

## Validate a stream

Save the [JSONL schema for `uv lock`](lock.jsonl.schema.json) as `lock.jsonl.schema.json` in your
project. Each schema describes one record for the named command. The consumer also needs to check
that the stream ends with exactly one result and that its `exit_code` agrees with the process
status.

This example uses Node.js 22 or later and `ajv` 8. It validates records one line at a time and
returns uv's exit code for a valid stream. The parser checks that each numeric token is a decimal
integer as emitted by `uv lock` and falls within JavaScript's safe integer range. Some size fields
can carry unsigned 64-bit values. Use a lossless parser and an integer-aware validator, such as
Python's `json` and `jsonschema`, to consume the full range.

```sh
uv_exit_code=0
uv lock --dry-run --output-format jsonl --preview-features jsonl > lock.jsonl || uv_exit_code=$?
node - "$uv_exit_code" <<'JS'
const Ajv2020 = require("ajv/dist/2020")
const fs = require("node:fs")
const readline = require("node:readline")

const validate = new Ajv2020({ strict: true }).compile(require("./lock.jsonl.schema.json"))
const lines = readline.createInterface({ input: fs.createReadStream("lock.jsonl") })
const status = Number(process.argv[2])
let result

lines.on("line", (line) => {
  if (result) throw new Error("Unexpected record after the result")
  const record = JSON.parse(line, (key, value, context) => {
    if (typeof value !== "number") return value
    if (!/^-?[0-9]+$/.test(context.source)) throw new Error(`Expected a decimal integer in ${key}`)
    if (!Number.isSafeInteger(value)) {
      throw new Error(`Integer in ${key} requires a lossless parser`)
    }
    return value
  })
  if (!validate(record)) throw new Error(JSON.stringify(validate.errors))
  if (record.type === "result") result = record
})
lines.on("close", () => {
  if (!result) throw new Error("Missing terminal result")
  if (result.exit_code !== status) throw new Error("Exit status differs from result")
  process.exitCode = status
})
JS
```
