# Rejecting release intervals with certified dependency bounds

**Withdrawn.** Do not use this prototype to implement release skipping.
Its standalone tests don't establish correctness under uv's upgrade policy.

**Scope of the original study.** The wheel hashes and checked-in project constraints are real. The counts below come from a reduced dependency walk and a finite-domain solver. This algorithm has not been integrated into uv. Its cold and warm elapsed-time effects are unknown.

## The simplest useful implication

In Aiomoto’s targeted boto3 upgrade, the selected Aiobotocore release requires botocore <1.43.57. Each of 60 newer boto3 wheels requires a different minimum botocore version. Every one of those requirements implies **botocore >=1.43.57**.

Learn that weaker bound for the certified set of parent versions. The result remains true even if the decision imposing the cap changes. A version in that set can still be selected if the cap is lifted. At that point its full dependencies must be added normally.

To prove membership, start with a digest-verified sidecar. The probe identifies two numeric spans in the headers, the parent version and an unconditional dependency’s lower bound. Substitute a candidate version only in those spans. If the complete body matches that specific wheel’s advertised SHA-256, the dependency bound is known without parsing the target again. A mismatch ends the block. Unsupported metadata returns control to the ordinary solver. Each block records an explicit set of versions. A missing release cannot be silently included.

| Restored-lock lead | Rejected wheels | Certified blocks | Origin body reads | Header inspections |
| --- | ---: | ---: | ---: | ---: |
| Aiomoto | 60 | 2 | 61 → 2 | 61 → 3 |
| Aiobotocore, July | 80 | 3 | 81 → 3 | 81 → 4 |
| Aiobotocore, August | 54 | 2 | 55 → 2 | 55 → 3 |
| AWS Labs API MCP server | 87 | 4 | 88 → 4 | 88 → 5 |
| Compatible newest release | 0 | 0 | 1 → 1 | 1 → 1 |

These are single-edge walks in the frozen 1.43 final-release cohort, conditional on the indicated botocore restriction and including the first release it does not reject. Reads count consultations of the body oracle during the walk. Setup verifies all sidecars separately to establish ground truth. The Aiomoto walk hashes 393,860 additional bytes in prediction trials. It excludes overlapping prefetches, other edges, index and project costs, builds and caches. Reconstructing metadata one release at a time can achieve the same read count here. The interval proof additionally reduces header inspections, decisions and indexed clauses.

The AWS Labs row has a confound. A constant s3transfer requirement already conflicts on 86 of the 87 rejected releases. That blocker does not apply to Aiomoto or these Aiobotocore locks.

## Does propagation use the summary?

The second test models lazy dependency addition, merging of identical requirements, LIFO propagation, prior-cause analysis and backjumps. There is an abstract package that supplies the botocore cap and another that asks for boto3. The 117 parent versions' dependency bounds come from their verified sidecars. Other constraints, forks, networking, and uv’s manual reprioritization are absent.

| Decision order or control | Stock attempts | Live bound | Immediate remembered bound | Confirmed remembered bound |
| --- | ---: | ---: | ---: | ---: |
| Cap before parent | 66 | 8 | 8 | 8 |
| Parent before cap | 67 | 67 | 10 | 11 |
| Unsatisfiable | 65 | 7 | 7 | 7 |
| Must lift temporary cap to solve | 69 | 11 | 11 | 11 |
| Stale hint after one conflict | 10 | 10 | 10 | 10 |

When the parent is chosen first, backjumping can remove the cap before the next attempt. Remembering a cap observed in conflict tells the verifier where to search. It never licenses an exclusion. Every resulting summary must stand on its own certified requirements. Using that hint immediately wasted 20 trial hashes in the stale-hint control. Waiting for a second distinct parent request inconsistent with it avoids those hashes, at the cost of one additional attempt on the real bound sequence.

Adding individual exact clauses for the same certified releases reduces attempts too. On the cap-first input it adds 58 clauses and performs 285 inspections. The block variant adds two clauses and performs 37 inspections. All variants agree on selections in all eight reduced graphs. Keeping a compatible older preference and choosing a compatible head both perform zero trial hashes.

Separately, the verifier checks all 117 blocker thresholds against independent header extraction, checks that the weaker bounds preserve solutions across 807,534 assignments, and tests eleven adverse cases. These include marker changes, duplicate fields, dependencies moved into the description, changed Python support, digest corruption, and coverage with a hole.

## Reproduce

```bash
data=$(mktemp -d)
node prove.mjs capture "$data"
diff -u results.json <(node prove.mjs check "$data")
```

Capture downloads a pinned Simple response and 117 wheel sidecars outside the diagnostic. Check has no network fallback and verifies all SHA-256 values. The published result was executed in V8, with in-memory adapters for Node file, hash and network interfaces. Bodies were recovered from the original recorded sidecar and upstream release sources. Each matches the digest in the frozen Simple listing. The capture adapter fetched exactly 118 objects. Offline checking fetched zero. Replay rejected missing and corrupt files. Node CLI execution remains untested.

## Real uv trials to prioritize

All use a 2026-10-21T00:00:00Z cutoff and a restored committed lock. Run the following through frozen replay with stock uv before measuring a candidate.

```bash
uv lock --upgrade-package boto3 --exclude-newer 2026-10-21T00:00:00Z
```

| Purpose | Project and revision |
| --- | --- |
| Transitive cap, no configuration edits | [Aiomoto](https://github.com/owenlamont/aiomoto/tree/7898ea21edf857f98ad54ec0f6eea11b4483bb11). 113-package lock, nine marker partitions, PyPI and editable root only. The project exempts pydantic-settings from cutoffs, so its listing must also be frozen. |
| Fixed cap without a constant s3transfer conflict | [Aiobotocore, July](https://github.com/aio-libs/aiobotocore/tree/f7642592b5b78847bc89e8728e8a6088c501568c), [August](https://github.com/aio-libs/aiobotocore/tree/2026c1b2268f4881c42956628b6f0966460dbaf1). Auxiliary cases. Run with `uv --no-config` on both sides. These historical manifests cap the CLI below the stock version. Their only uv configuration is required-version and default-groups. |
| Two simultaneous blockers | [AWS Labs](https://github.com/awslabs/mcp/tree/b558a7e9c55bae0542657e988a14c96ae18c4737/src/aws-api-mcp-server). The awscli pin supplies both restrictions. |
| Upgrade policy escape | [LiteLLM](https://github.com/BerriAI/litellm/tree/13e38582d17ee59c7eeaf718fcbc3749a07ae869). Real 458-package lock. No independent incoming edge caps botocore at its old preference. A summary must leave it upgradable. |

The first native test should check whether stock visits these releases and whether batching already hides most of their cost. A fresh-cache case can still have concurrent unused requests. A warm-cache case may spend more CPU hashing than it saves in parsing and propagation.

## Relationship to earlier work

This combines the fleet’s exact sidecar reconstruction and finite-domain varying-pin projection experiments. [uv-dev #317](https://github.com/astral-sh/uv-dev/pull/317) coalesced equal dependencies. Here each rejected Aiomoto wheel has a different dependency. [uv #21839](https://github.com/astral-sh/uv/pull/21839) looked ahead through cached releases against a fixed constraint. The certificate can cover releases that have never been requested, and its necessary bound remains valid across decision changes.

An integration could use PubGrub’s existing range-valued `State::add_dependency` API and report the common bound as the reason. Keep the full candidate expansion separate from partial evidence. Scope a certificate to the exact wheel uv would use. Handle or conservatively exclude sources that can change, other indexes and installed artifacts, overrides and exclusions, user-provided metadata, marker and variant selection, hash policies and availability rules. Only widen between certified versions after checking the complete selectable universe. Cap hash work and test both the live and confirmed-hint policies. The standalone verifier establishes no correctness result for those integration boundaries.
