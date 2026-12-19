# Paired uv timings

Start with a baseline-only run. Use stock timings and separate diagnostic traces to pick the slow cases. Then add the candidate binary and rerun. A comparison belongs to one project, resolver operation and cache state.

## Quick check

Use a disposable Linux VM with Node.js 22.16.0, OpenSSL 3, curl, iproute2, util-linux and GNU coreutils. Use trusted source trees and enough local disk for a project copy, a warm cache and writable overlays. Linux must support overlayfs on the scratch filesystem. Use a private network and mount namespace. For example, where unprivileged namespaces are available, start a shell with

```sh
unshare --user --map-root-user --mount --propagation private \
  --net --pid --fork --mount-proc /bin/sh
ip link set lo up
```

In that shell, from this distribution, run

```sh
sha256sum -c SHA256SUMS
node test-pairs.cjs
(cd ../replay && timeout -k 5 60 node smoke.cjs)
node smoke-pairs.cjs ../replay
```

The smoke test uses curl and a stub program with a PyPI response and a PyTorch byte range. It checks the real adapter, including project/cache restoration and nanosecond ctimes, A/A and A/B runs, replay misses, timeouts, and an unsatisfiable exit. Its numbers have no performance meaning.

## Measure

1. Outside the isolated namespace, build stock and candidate from full checkouts with the same optimized profile, compiler and flags. Save build logs. For a PubGrub patch also save `cargo metadata --locked --format-version 1` and the exact dependency checkout. Keep instrumented builds separate.
2. Prepare a clean project tree. Include all workspace members, relative sources, Git metadata needed by the build, and the real starting lock for upgrades. Keep compiler outputs, virtual environments, caches and secrets out. Avoid background services, linked Git worktrees, Git object alternates, external paths and external symlinks. Keep all inputs immutable for the run.
3. Follow [the replay instructions](../replay/README.md) to capture and freeze a common fixture for both binaries. Match this runner's commands and env during capture. Run the replay server's smoke test too.
4. Copy `langflow-example.json` for each workload. Fill in paths, hashes, build and host provenance. The runner records this information. Check the declarations against your checkouts and build logs. The cutoff is an explicit exclusive instant.
5. Inside the isolated namespace run `node run-pairs.cjs /absolute/path/to/spec.json`. Give it a writable output parent on local disk, outside any repository. Collect the printed directory. It contains `summary.json` only when the whole group passes its timing checks. A replay miss invalidates the group. Extend and freeze the fixture outside timing, then rerun both arms.
6. Repeat for the other cache state and controls. To independently confirm a result, rerun from a new prime with `reverse: true`. Report each workload and cache state separately, including any regressions. Publish raw samples with the input manifest, build provenance, fixture digest, diagnostic counts and correctness checks.

| Field | Interpretation |
|---|---|
| source, project | Whole restored tree and path within it to the workspace lock root |
| simSha256Sums | SHA-256 of the installed replay release's SHA256SUMS |
| langflowCPU | Allows the two PyTorch origins. Their requests are included in seed freshness checks. |
| mode | `fresh` removes the initial lock. `full` adds `--upgrade`. `targeted` adds `--upgrade-package <package>`. |
| candidate | Null during baseline screening, then absolute binary path |
| cache | `cold` starts with no uv cache contents. `warm` starts with the result of one untimed, initially cold stock run of the same operation. |
| warmSeedWaitMs | Optional wait after sealing the prime. Disclose it. Useful to benchmark a warm disk cache with deliberately stale Simple responses. |
| blocks | Two pairs per block. Eight blocks give 16 pairs per comparison. |
| timeoutMs | Limit for each uv process, including priming |

## Read the results

The runner always measures stock against itself (`AA`). Adding a candidate also measures it against stock (`AB`). Each four-trial block runs A,B,B,A. The order of AA and AB blocks alternates. Independent confirmation can reverse the order within blocks to B,A,A,B.

- Arm medians are elapsed milliseconds, including process startup and exit notification.
- The paired percentage is `100 × (B/A − 1)`. Negative means faster. AA uses two stock samples with the same labels.
- Each block summarizes the two paired ratios with a geometric mean. The 95% interval estimates the population median of these block changes. It uses exact binomial order statistics and assumes independent blocks with the same population median. Fewer than six blocks give a null interval. Also inspect the AA distribution, run order and variation between independent sessions.
- The median absolute paired percentage and the pair range describe trial-to-trial spread. The AB and BA order medians help detect an order effect.
- Lock hashes are checked for determinism per binary. Different outputs between binaries are counted and saved for review. They do not automatically fail a trial.
- Each numbered directory retains the command outcome, wall-clock timestamps, elapsed time from a monotonic clock, stdout, stderr and the proxy event log. The proxy distinguishes modeled delays from real service times. Its byte count is bytes queued, before accounting for any client cancellation.
- A failure preserves the logs and prevents a summary. Check stderr to distinguish an unsatisfiable input from a build error. Report timeouts and infrastructure failures separately.

## Restoration details

On Unix, uv checks local metadata against file **ctime**. Even a reflink copy changes ctime. This runner copies the clean project once, then mounts a fresh writable overlay at a fixed path per trial. For warm trials, it seals the prime's writable cache layer and uses it as the common lower layer. The initial lock and prime cache are never used as writable upper layers in timed trials. Before each trial the runner checks file timestamps and directory identities in the mounted view.

All mounting, priming, process setup for the proxy, fixture verification, hashing and result collection are outside the measured interval. The OS page cache is left warm. Cold describes only the isolated uv cache. The overlay cost is included for both arms. Confirm promising results on a native filesystem snapshot if copy-up affects the workload.

The runner rejects a group if a primed response could expire between its first and last timed trials. In replay v2 with uv 3f339bd, a response expires at the earlier of rebased Date + lifetime and request time + lifetime − Age. Both Date and request time fall in the prime's interval up to clock rounding. The runner widens that interval by two seconds on each side and checks clock drift. If this rejects a group, inspect the freshness boundary before starting a new group. Warm runs save a `freshness.json` signature of nominal fresh/stale status by replay ID, including cancelled priming requests. Compare those signatures when checking warm results across sessions. Request policy can still force revalidation of a nominally fresh entry. The actual age since the prime is recoverable from each trial's start and the prime's end.

## Scope

This runner covers anonymous PyPI workloads and Langflow’s explicit PyTorch
CPU index. Keep the project's index settings. Check diagnostic logs for cache
hits and actual resolution, especially on upgrades and when workspace metadata
is dynamic. Priming fails closed if a PyTorch 304 would require merging cache
headers to determine its lifetime.

The runner checks restoration, replay and timing integrity. Separately check
diagnostic work counts, marker coverage, source and upgrade policy, failure
explanations and adversarial inputs before grading a revision.
