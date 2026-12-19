# Why the ordering candidate is withheld

The [guarded candidate](https://github.com/astral-sh/uv-dev/commit/1f879a97c5f71aa5d00ee19f1e77192d680ad83f) only retries a base if its live versions are permitted by the most recently selected proxy. Across all 6,561 four-release base/extra requirement patterns with a fixed shared pin, this kept all 243 wins of the unguarded retry and eliminated its 756 regressions.

**The guarantee did not generalize.** In 2,500 generated problems with mutable peers, cycles, discovery and conflict priorities, the guarded retry loaded an additional base release in 65 cases. It changed four solutions. Every returned solution satisfied its dependencies. Requiring every existing clause incident to the alias family to be contradicted reduced the additional-read count to 31. An extra read is a risk if that release has a broken source distribution.

Run `node adversarial.mjs`. Its first example isolates the failure. Root requires aux 1, peer and entry. Peer 3 requires aux 2 and target[doc] 4. Rejecting peer 3 leaves the target with singleton priority. Peer 2 requires shared <2 and late !=2. Entry requires target[doc]>=1. Target 3 requires shared >=2. Late 3 requires shared >=2 and target[doc] <4. Late 1 requires target[doc] <4,!=2. Omitted dependencies are empty. Peer and late have versions 1 through 3. Target has versions 1 through 4. Stock model reads target 4,3,1. Guarded retry reads 4,3,2,1. Both select 1.

With discovery and conflict priority changes, manual backtracking, and unused gaps between releases, the reduced Dify case still improved from 560 attempts / 24 jumps to 223 / 3. All models read the same 25 base releases in that case. Thus the Dify reduction alone misses a material tradeoff.

[All model results](adversarial-results.json). Both programs ran in V8. Neither establishes an observed uv failure, work count, or wall time. Neither models Python builds, multiple indexes or marker forks.
