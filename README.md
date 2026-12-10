# Reduce overhead in uv tool run and uv format

Issue: astral-sh/uv#23675

Classification: enhancement

## Summary

The report asks to reduce startup overhead for two commands that invoke Ruff. On macOS arm64 with uv 0.13.13 and Ruff 0.17.6, the reporter measured 20 warm-cache runs and reported medians of 27.6 ms through `uv --offline tool run` versus 10.5 ms for `ruff check`, and 24.4 ms through `uv --offline format` versus 10.9 ms for `ruff format --check`. The tool run used a clean tool directory and an exact Ruff pin; format used `--no-project` and an exact version. The reporter also observed about 5 ms less overhead when providing the Ruff executable via `RUFF`.

astral-sh/uv#17332 is the closest prior `uvx` discussion, but focused on avoiding private-index work. The related PRs explain the current tool-environment cache, the distinction between hits and concurrent misses, the formatter’s install lock, and the `RUFF` override. None was found to track this warm-cache optimization.

## Draft response

Your benchmark highlights two separate startup paths. In uv 0.13.13, the ephemeral `uv tool run` path discovers Python and resolves requirements before looking up the cached environment. With an exact version, `uv format` skips the version manifest, but it still builds an HTTP client and takes the binary cache lock before checking for the executable. That confirms the work happens, not how much time each step takes. The next useful step is to profile the two warm-cache paths separately before changing cache validation or install locking. For now, you can run the Ruff executable directly for linting and set `RUFF` to that executable if you want to keep using `uv format` without its binary lookup and install path.

## Classification

The report asks to reduce latency on two successful offline cache-hit paths. The release source confirms that both wrappers do setup before reuse, but it does not establish incorrect output, a broken cache hit, or a regression. The closest earlier `uvx` report focused on private-index resolution and cache policy, not the already-offline overhead or `uv format`.

## Maintainer feedback

A maintainer questioned whether the reported millisecond-scale overhead warrants changes, but is open to reviewing straightforward ways to skip work without weakening security or correctness. No optimization was endorsed. For any candidate, measure the warm-cache savings and verify that it preserves the relevant cache validation and concurrent-install guarantees.

## Related

- astral-sh/uv#17332 (closed issue), **Eliminate dependency resolution for frequent `uvx` calls**: The same environment can be reused after resolution on repeat `uvx` calls. The discussion focused on private-index latency and cache-control or offline-first policy; the reporter closed it after receiving guidance. The new benchmark is already offline and also covers `uv format`.
- astral-sh/uv#4784 (merged PR), **Cache tool environments in `uv tool run`**: Implemented the environment cache requested in astral-sh/uv#4752, deliberately keying reuse on the interpreter and the resolved requirements. It explains why reuse follows resolution, rather than tracking a faster warm-cache path.
- astral-sh/uv#23123 (merged PR), **Avoid building duplicate cached tool environments**: Fixed concurrent cold-cache builds from astral-sh/uv#23115 by locking after an environment miss and checking again. Existing environment hits skip that lock, but the change does not bypass interpreter discovery or resolution.
- astral-sh/uv#15551 (merged PR), **Lock during installs in `uv format` to prevent races**: Introduced the binary cache lock to fix concurrent Ruff installation failures in astral-sh/uv#15513. The lock is relevant to the current hit path, but the fixed failure was an install race, not warm-cache latency.
- astral-sh/uv#19821 (merged PR), **Add `TY` and `RUFF` env vars for providing paths of binaries used by `format` and `check`**: Added the `RUFF` override used in the follow-up measurement. It bypasses uv’s managed binary path when a Ruff executable is supplied; it does not speed up that path.

## Supporting evidence

- The 0.13.13 tag shows interpreter discovery in `crates/uv-tool-commands/src/run.rs:823` and the call to `CachedEnvironment::from_spec` in `crates/uv-tool-commands/src/run.rs:1192`. `crates/uv-environment-operations/src/environment.rs:79` resolves requirements before the content-addressed environment lookup at `crates/uv-environment-operations/src/environment.rs:234`. Reusing the environment avoids reinstalling it, not resolving its requirements.
- In the same tag, `crates/uv-project-commands/src/format.rs:77` selects an explicitly supplied executable before entering the branch that builds the HTTP client. The exact-pin branch at `crates/uv-project-commands/src/format.rs:130` does not consult the version manifest. `crates/uv-bin-install/src/lib.rs:733` takes the lock before checking whether the executable exists; a hit returns before fetching. On Unix, the miss path also sets executable permissions after download, so any lock-free hit check must distinguish a ready binary from an installation in progress.
- The source establishes the ordering, not the individual timing costs. The timing measurements above are the reporter’s, not independently reproduced.

## Search scope

Searched open and closed issues via authenticated `gh` for each command’s startup latency and overhead, warm-cache behavior, the reported versions and flags, and alternatives such as `uvx`, ephemeral environment reuse, and binary fast paths. Searched open, closed, and merged PRs via `gh` and followed changelog, issue, and PR references for interpreter discovery, resolution, client setup, cache locking, and Ruff overrides. Ruled out astral-sh/uv#10380 (network fallback/cache policy), astral-sh/uv#9688 and astral-sh/uv#10136 (PEP 723 script lockfiles), astral-sh/uv#17371 (slow first execution after a fresh sync), astral-sh/uv#20359 (workspace discovery, bypassed by `--no-project` here), and astral-sh/uv#23389 (general cold executable startup via linker ordering).
