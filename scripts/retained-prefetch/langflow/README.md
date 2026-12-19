# Does the request reduction generalize to Langflow?

**No.** The deferred-batch policy never activated. Of 550 modeled solves, 146 backjumped and 47 started a batch. None deferred a release or saved a request, even in the combination tests below.

## Reproduce offline

```sh
node simulate.mjs > runs.json
node simulate.mjs --summary > observed-summary.json
```

The [checked-in summary](summary.json) and [per-case results](runs.json) come from running these JavaScript functions in V8. No uv binary was run. The simulator pins queue parameters and computes times from the solve trace. It does not serve HTTP or measure elapsed time.

[Registry](pool.jsonl) · [roots and locks](index.json) · [source Git blob IDs](blobs.json)

The [fixture builder](verify-inputs.mjs) reconstructs both data files from Git blobs. For an independent byte comparison, fetch the listed objects into local clones and run `node verify-inputs.mjs PATH_TO_LANGFLOW PATH_TO_PYPI_DATA`. There is no network access in either script. I verified all 63 source Git blob IDs, packed the corpus and tested the pack/unpack round trip in V8. The Node command-line wrappers are unexecuted.

The registry pools releases from 22 historical Poetry locks, plus compatible releases from 23 published PyPI histories. A single tag can therefore see releases newer than its project. Each root is solved with all pins preferred, no preferences, and each of the 23 package upgrades. The model uses Python 3.10.14, unconditional dependencies and no extras. Version sets include points between releases for range widening. Tags are correlated.

## What does stock already overlap?

PubGrub enumerates undecided assignments derived at the current decision level. It does so **before** choosing a package. My earlier model used the choice heap at that point. This made it look as though uv could start requests for newly discovered siblings earlier. With the [actual iterator](https://github.com/charliermarsh/pubgrub/blob/6449055dabbd4f0d6b8387c06746751dd47d1d8c/src/internal/partial_solution.rs), the proposed sibling pass made no difference on any case. That experiment was discontinued.

## When do two changes save the same work?

On the hardest v0.6.5 full upgrade, retention and waiting for a distinct release both eliminate the same batch of eleven unused langchain-community releases. Stock chooses twenty distinct releases of that package and then revisits the twentieth, starting a third batch. With retention the twenty choices stand. With the distinct-release policy the revisit leaves the batch pending.

| v0.6.5 full upgrade | Attempts | Requests | Modeled cold ms | Modeled revalidation ms |
| --- | ---: | ---: | ---: | ---: |
| Stock | 1,241 | 702 | 7,138 | 2,318 |
| Range deferral | 1,241 | 702 | 7,138 | 2,318 |
| Guarded retention | 1,133 | 691 | 7,111 | 2,318 |
| Wait for distinct release | 1,241 | 688 | 7,027 | 2,238 |
| Both of last two | 1,133 | 688 | 7,027 | 2,238 |

On all 550 inputs retention saved 8,597 attempts in total. Three inputs increased attempts by up to 25. One solve changed selections, including a datasets downgrade and fsspec upgrade (see v1.0.14 in runs.json). Both solutions satisfy the projected requirements. This does not establish equivalence under uv policy.

**A fully primed cache reverses one win.** Waiting for a distinct release starts the batch from the later candidate. In v1.0.14’s full upgrade this loads three unused langchain-community releases (0.2.9, 0.2.7 and 0.2.6). On the default link it saves 20 cold model ms, but waiting for them adds 31.72 fresh-cache model ms. The combined policy regresses by up to 78 model ms on the slow shared link. Range deferral does not change any of these costs.

## Reading runs.json

`counts` lists the work columns. Each case's `work` contains the stock counts and the change with retention. A scalar zero means every column matched. `different` lists each changed selection and both values.

Each `network` row corresponds to one entry in `settings`. Within a row, the first vector gives stock costs, using the columns in `costs`. The remaining vectors give per-column differences from stock. In order they test

1. Deferring speculation beyond the observed version range.
2. Guarded retention of intervening decisions when backjumping.
3. Both.
4. Issuing extra sibling prefetches after refreshing the choice heap.
5. Starting a due batch only on the next distinct release.
6. Method 5 plus retention.
7. Method 6 plus range deferral.

All models check final solutions. Each network scenario also reruns stock and checks exact equality.

The default link has 16 response slots, a 20 ms round trip and 4 MiB/s shared bandwidth. Index bodies cost 64 KiB and wheel sidecars 16 KiB. A sibling’s sidecar can only be scheduled after its index response arrives. Some scenarios give each request its own link. Stale runs revalidate hits at 256 bytes each. Fresh runs serve hits instantly. Both variants start with the same stock-primed cache. There is no modeled CPU, disk, cancellation or uv async worker limit. Local langflow-base and the virtual root have no HTTP requests.

## Credits

The fleet supplied the historical corpus and finite solver (113df689, b9e09e40), registry enrichment (57db1962), and retention and distinct-release experiments (0313bebf, 3a767e81). I added the uv request schedule, event-driven transport, range-deferral policy, offline fixture and combination tests. The v1-qualified result remains unavailable.
