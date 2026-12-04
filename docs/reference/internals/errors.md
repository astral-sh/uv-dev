# JSON error reports

Use `--error-format json` to emit an experimental JSON object on stderr when uv reports a command
error. The object occupies one line. Read the process exit status and handle ordinary stderr lines
from progress, warnings, argument parsing, and child processes.

```console
$ uv lock --error-format json
```

The `errors` array follows the displayed error and its causes, with source annotations,
informational context, and hints. For an invalid requirement in an included file, the first entry
identifies the requirement and the directives that led to it. Source ranges refer to the original
decoded input, with one-based lines, zero-based UTF-8 byte columns, and an exclusive end. uv selects
the source windows for display and masks URL credentials within them. A source can also be
identified by its name and position alone. The schema is experimental and can change between
releases.
