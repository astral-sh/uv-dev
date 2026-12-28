# Update smallvec to 1.16.7 (GHSA-qh3p-ghwg-hcr4 / CVE-2026-158950)

Issue — astral-sh/uv#24231

Classification — enhancement

## Summary

The reporter says vulnerability scanners flag the uv binary because it includes a version of `smallvec` covered by CVE-2026-158950. They request a `Cargo.lock` bump to 1.16.7 and suggest the pending 2.0.0 upgrade as an alternative.

astral-sh/uv#24151 merged the 1.16.6 update and listed 1.16.7 as pending. astral-sh/uv#2658 lists the proposed 2.0.0 upgrade.

## Draft response

Thanks for flagging this. The advisory applies to smallvec’s `impl_bincode` feature, which requires `bincode`. That dependency is absent from the lockfiles for uv 0.14.0, 0.13.17, and main, so those builds don’t include the affected code. We can pick up 1.16.7 in a routine Cargo.lock update so new builds use the patched version.

## Classification

The request is to update a Rust dependency so version-based scanners stop flagging uv. Upstream metadata confirms that the affected impl_bincode feature requires bincode, which is absent from the locked graphs for both reported releases and main. The earlier PR applied 1.16.6, and the dashboard tracks a separate major upgrade.

## Related

- astral-sh/uv#24151 — Update Rust crate smallvec to v1.16.6 (merged). The December 21 lockfile update moved smallvec from 1.16.5 to 1.16.6. Renovate listed 1.16.7 as pending, and the merged diff explains the version still on main.
- astral-sh/uv#2658 — Dependency Dashboard (open). The dashboard lists the smallvec 2.0.0 upgrade under Pending Status Checks. This is the major upgrade the reporter proposes as an alternative to the 1.16.7 lockfile bump.

## Supporting evidence

- The release tags for uv 0.13.17 and 0.14.0 were published December 16 and 17, respectively. Both lock `smallvec` 1.16.5. The checked-out and remote main lockfiles use 1.16.6. Each lockfile omits `bincode` and lists no dependencies for `smallvec`. [0.13.17 lockfile](https://github.com/astral-sh/uv/blob/0.13.17/Cargo.lock), [0.14.0 lockfile](https://github.com/astral-sh/uv/blob/0.14.0/Cargo.lock), [main lockfile](https://github.com/astral-sh/uv/blob/main/Cargo.lock)
- The CVE record identifies the affected range as 1.15.0 up to 1.16.7 and requires `impl_bincode`. The registry lists `bincode` as a required dependency when that feature is enabled. Upstream published 1.16.7 on December 19, before the December 21 merge of the 1.16.6 update. [CVE record](https://www.cve.org/CVERecord?id=CVE-2026-158950), [upstream advisory](https://github.com/smallvec/smallvec/security/advisories/GHSA-qh3p-ghwg-hcr4), [crate index](https://index.crates.io/sm/al/smallvec), [1.16.7 release](https://github.com/smallvec/smallvec/releases/tag/v1.16.7)
- The workspace requirement `smallvec = { version = "1.13.2", default-features = false }` permits 1.16.7. A targeted `cargo update -p smallvec --precise 1.16.7` is the proposed lockfile change. The published 2.0.0 crate drops the `impl_bincode` feature and falls outside the current requirement. [Workspace manifest](https://github.com/astral-sh/uv/blob/main/Cargo.toml), [crate index](https://index.crates.io/sm/al/smallvec)

## Search scope

Searched open and closed issues and open, closed, and merged PRs for both advisory IDs, smallvec, versions 1.16.5–1.16.7 and 2.0.0, impl_bincode, and the length-prefix wording. Searched scanner findings and periodic dependency updates separately from the optional-feature cause. Checked recent PRs and Cargo.lock commits since the upstream patch, both Renovate branches, and the dashboard and prior update discussions. The preceding 1.16.5 bump in astral-sh/uv#23755 predates the advisory. Scanner reports astral-sh/uv#23465, astral-sh/uv#23280, astral-sh/uv#22936, and astral-sh/uv#19236 concerned other dependencies. No separate issue or PR for the 1.16.7 bump was found.
