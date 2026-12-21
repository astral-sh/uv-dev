# Stack overflow when building packages from source

**Issue** astral-sh/uv#24171

**Classification** bug

## Summary

The reporter sees intermittent stack overflows while building dependencies from source on x86_64 NixOS and Windows 11 with Python 3.15.2. They report that uv 0.13.17 completes the example and that uv 0.14.0 and development commit `cb34a65a28e3f44e3fc2f2f4df026345965c654e` can crash.

A 0.14.0 debug build aborts during forced dependency source builds. A maintainer independently reproduced the overflow with many nested source builds. The closest related work covers a fixed Windows wheel-unpacking overflow and an open change for deeply nested marker comparisons.

## Reproduction

The maintainer has a separate reproduction involving many nested source builds. The discussion does not include that reproduction’s dependency graph, command, platform, or build profile. The minimum nesting depth and the code path that exhausts the stack remain unknown.

### Reporter’s example

The example declares Python `>=3.15` and has one direct dependency, `pre-commit`. The NixOS log records this command from the example’s `subtrees/uv` checkout, with the project root two directories above.

```sh
cargo run -- --verbose --directory ../.. run --no-binary -- pre-commit --version
```

Cargo ran an unoptimized uv 0.14.0 binary. The `--no-binary` flag forces dependency builds from source. The reproducer was reviewed as text and was not executed.

The maintainer’s reproduction gives the investigation a way to isolate which nested builds trigger the overflow. The published uv 0.14.0 binary can still be checked against the reporter’s example by running `uv run --no-binary -- pre-commit --version` from the project root.

## Classification

uv aborts on its CLI thread during dependency source builds. The reported 0.13.17-to-0.14.0 change indicates a regression in the tested setup. The attached log confirms an unoptimized 0.14.0 build, so the published binary’s behavior remains unverified. The closest existing cases have different demonstrated triggers.

## Related

- astral-sh/uv#12769 (closed). The closest historical crash during package preparation. Maintainers reproduced it on a Windows release binary with prebuilt wheels and source builds disabled. The new log shows uv’s main2 thread overflowing on NixOS during forced source builds.
- astral-sh/uv#12839 (merged). Fixed the Windows wheel-unpacking overflow from astral-sh/uv#12769 by increasing worker stack sizes and shipped in uv 0.6.15. The new report concerns a later version boundary and the CLI thread. A shared cause has not been established.
- astral-sh/uv#24138 (open). Reduces stack use in the CLI and resolver and makes two marker operations iterative. Its demonstrated crash requires thousands of marker conditions. The supplied source-build example and log provide no evidence of that trigger.

## Supporting evidence

- The reproduction project has a single direct dependency on `pre-commit`. Its documented command runs `uv run --no-binary -- pre-commit --version` through Cargo so uv builds dependencies from source. [Reproduction](https://codeberg.org/JasonYundt/uv-stack-overflow-when-building-packages-bug-reproduction)
- The NixOS log shows Cargo’s `dev` profile, `target/debug/uv`, and `DEBUG uv 0.14.0`. uv resolves 12 packages, starts several source builds, and reports a completed build for `packaging==26.4` before `main2` overflows. The log identifies the crashing thread and phase. The failing call remains unknown. [NixOS log](https://gist.github.com/Jayman2000/ad9b69b953ebd6ed63bedf9fefe0de87)
- The 0.14.0 source names the thread that runs the CLI’s Tokio runtime `main2`. In astral-sh/uv#11837, a maintainer noted that unoptimized builds can use more stack for nested futures. The reporter there confirmed a crash with the published Windows executable and local prebuilt wheels. Discussion was consolidated in astral-sh/uv#12769. [uv 0.14.0 CLI source](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv/src/lib.rs#L3088-L3112)

## Search scope

Searched this repository’s open and closed issues and open, closed, and merged PRs using authenticated gh. Literal queries covered “stack overflow,” “has overflowed its stack,” the fatal runtime error, main2, uv run --no-binary, pre-commit, the reported versions and commit, and the platforms. Conceptual searches covered crashes during source distribution preparation and build isolation. Separate cause and fix searches covered recursive build dependencies, resolver recursion, wheel extraction, stack size, and UV_STACK_SIZE. PR keyword search did not surface known matches, so I also checked PR listings, followed issue timelines and maintainer comments, and compared 0.13.17, 0.14.0, and the reported development commit. Ruled out astral-sh/uv#23091 and its fix astral-sh/uv#23654 because they concern parsing deeply nested PEP 508 parentheses, and astral-sh/uv#19672 and its fix astral-sh/uv#19695 because they concern reporting unsatisfiable resolutions.
