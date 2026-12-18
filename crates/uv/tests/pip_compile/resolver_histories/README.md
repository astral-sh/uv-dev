# Resolver errors across PyPI release histories

Each failure has a nearby successful resolution. The contrast matters when interpreting the error.

| History | What fails? | What makes it resolve? |
| --- | --- | --- |
| [Boto3](sdk.rs) | Every 1.34 patch requires a newer Botocore than `<1.33`. | Allow Botocore 1.34.70 and uv backtracks to the matching SDK patch. |
| [FastAPI](fastapi.rs) | Starlette 0.20.4 is too old for every release in the requested range. Starlette 0.34.0 falls *between* ranges. | Starlette 0.35.0 resolves with FastAPI 0.109.1. |
| [Requests](requests.rs) | Some releases reject the urllib3 pin. Others were yanked. | Pinning a yanked release permits uv to use it and shows which urllib3 versions it actually accepts. |
| [Open WebUI](open_webui.rs) | Several different Chroma pins lead to the same ONNX Runtime wheel rejection on CPython 3.13. | The projected graph resolves for CPython 3.11 on the same target platform. |

Run the cases against a local index with

```console
cargo test -p uv --features test-python --test pip_compile resolver_histories::
```

## What's in the indexes?

Packse serves synthetic wheels locally. The four histories above retain the real release numbers
and metadata for the dependency paths under test. Unrelated dependencies are omitted, so the full
graph on PyPI can produce a different sufficient reason for failure.

[Additional cases](wheel_history.rs) use fictional release histories to distinguish shared wheel
failures from releases that failed for other reasons.

[Boto3](sdk.rs) and [Open WebUI](open_webui.rs) document the series, artifact selection and target
assumptions alongside their tests.

### FastAPI and Requests

To reproduce [the FastAPI](fastapi.toml) and [Requests](requests.toml) listings, use the wheel and
sdist filenames from PyPI's Simple API. Keep stable versions with files uploaded by the end of June
1, 2025 UTC. Use the filename to identify the version as uv sees it. For example, the only file
listed under urllib3 0.2 is `urllib3-0.3.tar.gz`.

Keep each release's Python requirement and yank reason. The cutoff applies to upload dates. PyPI
reports the yank status at capture time.

For the 45 releases matching `fastapi>=0.100,<0.116`, retain each wheel's Starlette requirement. For
the 21 matching `requests>=2.20`, retain the urllib3 requirement. Read these from the wheels'
`.metadata` sidecars. Each TOML table groups consecutive versions with the same retained metadata.
