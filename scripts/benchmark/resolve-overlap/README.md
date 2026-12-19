# Two experiments for repeated dependency walks

Both changes are **ungraded**. No elapsed-time winner has been established on a real uv lock or upgrade. The scheduler and membership tests here execute independent models. Their times and work counts are model outputs. No Rust build or test ran.

## Revisions

| Experiment | Commit in astral-sh/uv-dev |
| --- | --- |
| Stock | 3f339bd8176a51e7cc1d810b81a0dac46e79b722 |
| Sidecar prediction | f323e7b8947810630c18087d0ec9919770b82926 |
| Flat dependency memo | cc2b0a3e5ea3600f529a4e45e41eccce00e74da8 |
| Two-table dependency memo | 1a3de5a9bc686448660c1851eb81da6c0e40e5b0 |
| Prediction + two-table memo | df99c23515db63ce88c48b9bd2f22cab2a2063b0 |

All solver, lock and network code is from the stock revision except for each indicated change. PubGrub and the Cargo lock are unchanged.

## What the models show

### Overlap one more sidecar

During a descending walk, the current demand usually uses one slot of uv's next metadata batch. Switching from compatible versions to the in-order strategy consumes another slot. A solver that uses every prediction can still stop for a network round trip at the next batch boundary.

The candidate starts one hashed sidecar read on the second distinct choice in search order. If demand reaches the last predicted candidate or the end of an early batch, it predicts one more. It stops when the normal batches begin to overlap. There are at most eight unclaimed predictions. Two places are reserved for refills. Admission requires spare download capacity. A private receiver can pass a successful result to an ordinary validated request. A failed prediction is retried on demand. Solving cancels unclaimed predictions and still drains all stock requests.

| Modeled demand trace | Stock ms | Candidate ms | GETs, stock → candidate |
| --- | ---: | ---: | ---: |
| One open package | 460.25 | 359 | 80 → 80 |
| Parent reveals pinned child | 1,070.5 | 716 | 159 → 159 |
| Four known open packages | 824.75 | 769.5 | 320 → 320 |
| Parent reveals three pinned siblings | 1,337.5 | 979.25 | 317 → 317 |
| Four levels, one package each | 2,291 | 1,179.25 | 317 → 317 |
| Success after two rounds | 201 | 201 | 4 → 6 |
| One download slot | 7,954.75 | 7,954.75 | 159 → 159 |
| Irregular fan-out at four slots | 12,299 | 12,441.41 | 958 → 962 |

Except where indicated, these models visit 41 releases per package, pre-visit known siblings together, use 50 FIFO slots, charge 50 ms per response and 0.25 ms per decision, and drain required work. They omit project parsing, index fetches, builds, transfer sizes, bandwidth sharing and unrelated traffic. The irregular case advances three child versions per parent, runs for 89 rounds and charges 20 μs of CPU per hint. See the full grid in schedule.json for unfavorable inputs and sensitivity to a 50 μs response time.

On 12 Dagster dependency edges, I checked whether a neighboring release would match the exact pin from the next older parent. Of 2,122 adjacent stable, non-yanked parent pairs, 1,423 had distinct unconditional exact pins to available child releases. Walking past incompatible, fully yanked versions raises matches from 1,398 to 1,422. Many packages ship together. Deduplicating by child and transition gives 398 transitions and one remaining miss. dagster-fivetran yanked 0.25.1 while dagster 1.9.1 stayed available. This check assumes the relaxed scan has no other constraints. It omits Python and wheel compatibility, sidecar availability, cutoffs, preferences and solver order. The March 2025 metadata predates the requested 2026 upgrades.

The code deliberately skips predictions in more cases, including multi-index searches, sources, proxy routes, multi-wheel releases, missing hashes and unsafe materialization of cutoff diagnostics. Real runs need to check its reach and costs, including unused bytes, cache writes, authentication, retries and warnings on unused artifacts.

### Restore the record of added dependencies

uv already restores a prefix of its PubGrub incompatibility arena when resuming a sibling. The package/version membership record for added edges has the same lifetime. Its only writes are insertions, at two sites in the stock solver. Marker forks run depth-first. Truncating the active record to the saved length therefore restores exactly the membership whose edges the resumed branch owns. This excludes IDs allocated only by its sibling.

The two-table candidate looks up a package's first recorded version by package ID alone. Other versions share an overflow table. Both lengths form the checkpoint. A vacancy is committed only when the stock solver would add dependencies. This should preserve candidate selection and network requests.

An independent DFS model compared the flat and two-table algorithms to eager copies. It checked 2,095,861 membership probes and complete set equality after 117,152 restores across 2,048 seeds. Three deliberate mutations, each omitting a different restore, were caught. In a 2,000-probe singleton input, the logical version hash counts were 1,668 stock, 2,000 flat and zero with two tables. In a 2,000-probe single-package input with many versions they were 2,792, 2,000 and 1,997. These counts exclude allocator internals, collisions, resizing, compiler optimizations and the package ID hashes paid by all variants.

Initial forks share an empty prefix, so they offer no deep-copy saving. The committed Dagster and Dify locks have two and four initial resolution markers respectively. When a targeted upgrade can retain the lock's markers, savings depend on the membership lookups and any further splits. A full upgrade discards those markers. Compare these modes separately. On long version walks the overflow table adds a first-version comparison, and may clone a full version on repeated overflow hits. Rollback and hash table maintenance may cost more than copying on some tree shapes.

## Why these changes

- [uv #2452](https://github.com/astral-sh/uv/pull/2452) landed batched prefetch. [#8246](https://github.com/astral-sh/uv/pull/8246) bounded it with root constraints, and [#10029](https://github.com/astral-sh/uv/pull/10029) made its history fork-local. The prediction uses both restrictions.
- Eager upgrade prefetch in [#7427](https://github.com/astral-sh/uv/pull/7427) closed without a measurable effect. The priority experiments [#20082](https://github.com/astral-sh/uv/pull/20082#issuecomment-4867664476) and [#20084](https://github.com/astral-sh/uv/pull/20084#issuecomment-4867685679) lost their apparent gains under controlled networking. The hypothesis here is that the first request in a batch can start before the batch exists. The all-known control measures how much of that overlap uv already gets.
- [uv-dev #2191](https://github.com/astral-sh/uv-dev/pull/2191) proposes canceling unused stock requests, which requires reclaiming shared registrations. Keeping new predictions outside the shared registration map lets us cancel them independently.
- [uv #22769](https://github.com/astral-sh/uv/pull/22769) landed deferred fork cloning with lower peak memory and slightly higher runtime on its large project. [#22784](https://github.com/astral-sh/uv/pull/22784) and [Astral PubGrub #91](https://github.com/astral-sh/pubgrub/pull/91) then landed arena checkpoints. The new memo uses the same depth-first lifetime. The memo-only ablation is important because fewer cloned bytes may have little effect on elapsed time.

## Reproduce the diagnostics

From this directory, on a current Node.js release, run the following. Fixture download is outside all experiments. The pin probe verifies each file's Git blob ID.

```bash
diff -u membership.json <(node membership.mjs)
diff -u schedule.json <(node schedule.mjs)

data=$(mktemp -d)
revision=ea35b99da8e3a840b577584573378e599936dd05
for name in dagster dagster-aws dagster-cloud dagster-cloud-cli dagster-dbt dagster-dlt dagster-fivetran dagster-graphql dagster-hightouch dagster-pipes dagster-sling dagster-webserver; do
    curl --fail --location \
      "https://raw.githubusercontent.com/pombredanne/pypi-data/$revision/release_data/d/a/$name.json" \
      --output "$data/$name.json"
done
diff -u pins.json <(node pins.mjs "$data")
```

## Pending native validation

These commands have **not run**. In a full uv-dev checkout at the combined revision, run

```bash
cargo +1.100.0 fmt --all -- --check
cargo +1.100.0 test --locked -p uv-resolver
cargo +1.100.0 test --locked -p uv --test it --features test-python \
    metadata_lookahead_promotes_only_requested_successes
cargo +1.100.0 test --locked -p uv --test pip_compile \
    --features test-python,test-pypi,test-universal universal_siblings_reject_same_versions
cargo +1.100.0 test --locked -p uv --test lock \
    --features test-python,test-pypi,test-universal lock_disjoint_dependency_after_python_fork
cargo +1.100.0 build --locked --release --bin uv
```

The network test gates responses on subsequent GETs, forces a retry and holds a final unclaimed body open. The marker test forces two sibling environments to reject the same two releases and to select different valid versions.

For grader v1, build the revisions above in separate full worktrees with identical settings. Use the same frozen corpus and paired runner as the fleet. The scheduler model in this directory cannot stand in for an HTTP replay. Preserve immutable cache directives. Test each change in isolation and the combination, including cold and identically primed warm caches, stock A/A and untimed diagnostic passes. Check the real baseline traces for adjacent-version walks, nested marker forks and repeated selections before attributing time to either change. Reject runs with fixture misses, changed policies, stale membership, missing edges or altered failure explanations.
