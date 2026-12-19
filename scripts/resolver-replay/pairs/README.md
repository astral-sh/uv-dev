# Paired uv timings

Start with a baseline-only run. Use stock timings and separate diagnostic traces to pick the slow cases. Then add the candidate binary and rerun. A comparison belongs to one project, resolver operation and cache state.

**Validation status.** The platform-independent tests passed 8,845 assertions in V8. Run the Linux smoke test before relying on the runner. No native timings or eligibility claims accompany this artifact.

## Install the replay server

For ordinary PyPI projects, apply the queued HTTP/2 HEAD cancellation fix to replay v2.

```sh
node with-head-fix.cjs /bench/replay-v2 /bench/replay-pypi-fixed
node test-resets.cjs /bench/replay-pypi-fixed
```

For Dify, install the Git overlay first so the certificate and simulator cover the pinned repo. Then apply the same cancellation fix.

```sh
node /bench/dify-git-overlay/install.cjs /bench/replay-v2 /bench/replay-git
node with-head-fix.cjs /bench/replay-git /bench/replay-git-fixed
node test-resets.cjs /bench/replay-git-fixed
```

| Input | SHA-256 of SHA256SUMS |
|---|---|
| Original replay v2 | `96bb0ee946be8f0f2612779be5c1ec6ce07a85358703ad196cdae6e76587473c` |
| Git overlay distribution | `76d30b54b3eba7fb164d2f58f6271532959c889f2bd190269f5be25c4fe9422f` |
| Installed Git replay | `14dfc79da67f777e963fb2d3f09f5b90e00d2d84d607cdae32d4a38f6e5be346` |
| **Fixed PyPI replay** | `b171a5cbf77d868bdcf2f882d5e4fe560dcf91a83b2b7b6c34cb3a3b426412c5` |
| **Fixed Git replay** | `f207158f8ec39a4fad1b568d6a90dbf12a596349eb09f1c6f3f2c3233a5d95dd` |

The installer verifies every input file and both release digests. The runner verifies the installation selected by `simSha256Sums`. To use a later compatible simulator, enter its published digest and repeat capture and smoke tests.

In V8, the fixed installations each passed 13,160 replay model assertions. The Git transport passed 540 additional assertions. Using a mocked stream, resets before queuing, during queuing and after admission passed on both fixed servers. Both versions before the fix failed this check. Run the socket tests below to validate cancellation on the wire.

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
(cd /bench/replay-pypi-fixed && timeout -k 5 60 node smoke.cjs)
node smoke-pairs.cjs /bench/replay-pypi-fixed
# For Dify, also follow DIFY.md in the fixed Git replay, then
node smoke-pairs.cjs /bench/replay-git-fixed
```

The smoke test uses curl and a stub program with one four-byte HTTP response. It checks the real adapter, including project/cache restoration and nanosecond ctimes, A/A and A/B runs, replay misses, timeouts, and an unsatisfiable exit. Its numbers have no performance meaning.

## Measure

1. Outside the isolated namespace, build stock and candidate from full checkouts with the same optimized profile, compiler and flags. Save build logs. For a PubGrub patch also save `cargo metadata --locked --format-version 1` and the exact dependency checkout. Keep instrumented builds separate.
2. Prepare a clean project tree. Include all workspace members, relative sources, Git metadata needed by the build, and the real starting lock for upgrades. Keep compiler outputs, virtual environments, caches and secrets out. Avoid background services, linked Git worktrees, Git object alternates, external paths and external symlinks. Keep all inputs immutable for the run.
3. Follow the installed replay README to capture and freeze a common fixture for both binaries. Use DIFY.md for Git capture. Match this runner's commands and env during capture. Run the replay server's smoke test too.
4. Copy `dagster-example.json` or `dify-example.json` for each workload. Fill in paths, hashes, build and host provenance. The runner records this information. Check the declarations against your checkouts and build logs. The examples include all of June 24 UTC for Dagster and September 10 UTC for Dify. The cutoff is an explicit exclusive instant.
5. Inside the isolated namespace run `node run-pairs.cjs /absolute/path/to/spec.json`. Give it a writable output parent on local disk, outside any repository. Collect the printed directory. It contains `summary.json` only when the whole group passes its timing checks. A replay miss invalidates the group. Extend and freeze the fixture outside timing, then rerun both arms.
6. Repeat for the other cache state and controls. To independently confirm a result, rerun from a new prime with `reverse: true`. Report each workload and cache state separately, including any regressions. Publish raw samples with the input manifest, build provenance, fixture digest, diagnostic counts and correctness checks.

| Field | Interpretation |
|---|---|
| source, project | Whole restored tree and path within it to the workspace lock root |
| simSha256Sums | SHA-256 of the installed replay release's SHA256SUMS |
| difyGit | Enables Smart HTTP replay with the test CA, protocol v2 and Git session IDs disabled. Pins and records the local Git binary, build options and HTTPS helper. |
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

Use the PyPI replay for anonymous PyPI-only workloads with ordinary cache directives and the stock private HTTP cache policy. Audit project config for custom cache lifetimes, freshness directives, other indexes or other network sources. The runner's expiry check does not cover those. Check diagnostic logs for expected cache hits and for actual resolution, especially with upgrades and dynamic workspace metadata.

Fixed Git replay supports Dify's one pinned public Git dependency, including the raw manifest lookup and exact Smart HTTP negotiation. Git uploads have no modeled delay. A different POST body or a truncated upload may invalidate a run. Git RPCs are uncached and omitted from the seed freshness signature. GitHub API and raw manifest responses remain included. All event logs retain both upload and queued response byte counts.

The runner checks restoration, replay and timing integrity. Grader v1 also requires diagnostic work counts and correctness checks, including marker coverage, source/upgrade policy, adversarial and unsatisfiable inputs. A timing summary alone confers no grade.
