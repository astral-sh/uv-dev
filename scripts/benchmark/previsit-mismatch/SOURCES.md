# Inputs and scope

| Dataset | Registry | Interpreter | Operations |
|---|---|---|---|
| dify | Union of 12 historical Poetry locks | CPython 3.11.8 | Keep preferences, full upgrade, target unstructured/yarl/aiohttp/numpy |
| sparse | Union of 22 historical Langflow Poetry locks | CPython 3.10.14 | Keep preferences, full upgrade, target numpy/langchain/pydantic/transformers/httpx |
| interior | sparse + 375 real releases between its existing version bounds | Same | Same |
| newer | sparse + 424 real releases, including newer versions | Same | Same |
| wheels | 21 names from a frozen wheel metadata archive | CPython 3.11.0 | 15 root combinations, including an unsatisfiable AWS constraint, under two solver policies |

The Poetry projections keep unconditional base edges and model gaps between available releases. They don't resolve workspace members, marker forks or extra dependencies. Like the [native projection fixture](https://github.com/astral-sh/uv-dev/tree/d0cbcdf4c6e4e69ee51c6df38c3ba86f82aa78f4/scripts/retained-prefetch/langflow), each editable langflow-base becomes a project-specific registry wheel. This introduces two requests where the real editable project would need neither. The v0.6.5 workload predates that split.

The wheel holdout preserves proxy and extra-payload decisions. The replay requests no metadata for a proxy wrapper. An extra payload can share a base wheel's response and cannot trigger a batch. The predictor examines only unconditional dependencies between names in this projection.

## Frozen sources

- Manifest and lock blob IDs are in corpus/dify.cjs and corpus/langflow.cjs, from [Dify](https://github.com/langgenius/dify) and [Langflow](https://github.com/langflow-ai/langflow).
- The interior supplement is a compact table of published metadata from [pypi-json-data@7a1845f](https://github.com/grahamnedelka/pypi-json-data/tree/7a1845f372fb39af1e9e255c08993dbf2ebdc88e). The release cutoff for each name is the first compatible wheel upload of its highest original release. Its [MIT notice](licenses/pypi-json-data.txt) applies to that data.
- The newer supplement uses [pypi-data@ea35b99](https://github.com/pombredanne/pypi-data/tree/ea35b99da8e3a840b577584573378e599936dd05). It selects wheels uploaded from 2023-09-01 through 2024-09-30 and removes new records with missing mandatory dependencies. It leaves the original releases in place.
- The holdout reads [pypi-deps-db@e72a0d5](https://github.com/DavHau/pypi-deps-db/tree/e72a0d5d535bde034717a175c8228c237b18449c/wheel). Checksums are in holdout/hashes.cjs.

## Solver models

The shared research models follow [PubGrub@6449055](https://github.com/charliermarsh/pubgrub/tree/6449055dabbd4f0d6b8387c06746751dd47d1d8c). Solver files marked MPL-2.0 are distributed under the [Mozilla Public License](licenses/MPL-2.0.txt). They approximate uv's package priorities, dependency ordering, range widening and prerelease selection. Counts of searches include revisits that could hit uv's candidate cache.

This experiment adds pre-visit and discovery events to two independently developed finite solver models. The repairs, lost-exclusion replay, frontier retention and proxy-aware ancestor policy come from other contributors. The SHA-256s below identify their original model and corpus sources, before request instrumentation and module exports.

| Shared source | SHA-256 |
|---|---|
| Dify corpus | 13ff206431195d4b1458fe3b0868a9a90cda78fd4a6abfb5d545ec138dc3da17 |
| Langflow corpus | fe1cf6c7ba67e674dfceb397b16ff2a70423d87a4fee6169c9880a0a4d756465 |
| Interior supplement | 1a64eb7f706ee9f433841b31c9dc73c419dceae14655bbe510aaf54bac723b69 |
| Newer supplement | e7a11c3982e7dc3bf35b0ad71b0ce5cb88735374f4ee92e3466bc7e322a35968 |
| Poetry solver | 993b156b2e511607590e9016ad80c7afea7018f3de96537e4127f1f8f218166d |
| Corrected wheel solver | e529107d3eadb0bb30c7bf543a1b2fd87d246729656357524b077583a3250d62 |
