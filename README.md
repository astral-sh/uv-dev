# 0.13.15: `test_case_1_wheel` and `test_case_2_editable` fails

**Issue** astral-sh/uv#23885

**Classification** duplicate

## Summary

The reporter ran tests for `uv-build` 0.13.15 on OpenIndiana (illumos) with Python 3.14.11. The regular-wheel and editable-wheel cases of `editable_wheel_compression` both return `Io` / `NotFound` while opening `../../test/packages/built-by-uv/pyproject.toml`. The run reports 74 passed, two failed, and three filtered out.

astral-sh/uv#16849 is the canonical discussion for the missing build-backend test fixture. The merged PRs explain the fixture move, the original compression test, and the two current case names.

## Draft response

Both cases fail while opening the `built-by-uv` test fixture, before they check compression. The `uv-build` 0.13.15 PyPI source distribution contains these tests and omits the fixture. This is the same packaging issue discussed in astral-sh/uv#16849.

Please try `cargo test -p uv-build-backend editable_wheel_compression` from the root of a full checkout of the `0.13.15` tag. If it still fails there, please share the command and output in astral-sh/uv#16849.

## Classification

astral-sh/uv#16849 already covers downstream uv-build tests failing because the PyPI source distribution lacks the built-by-uv fixture. The new cases need that same fixture. Inspection confirmed the omission in 0.13.12 through 0.13.15 and confirmed that the 0.13.15 tag contains the fixture. The new report leaves its source artifact and command unspecified.

## Related

- astral-sh/uv#16849 (open), “packaging: How to run integration tests?” — Canonical discussion for testing uv-build on OpenIndiana. The same reporter ran `cargo test -p uv-build-backend` from the PyPI sdist and showed `NotFound` for the same `built-by-uv` fixture at its former path. A maintainer recommended a full checkout for its test data.
- astral-sh/uv#23533 (merged), “Parameterize independent Rust tests with test_case” — Split the existing compression test into the two reported cases while retaining their shared repository-relative fixture path. The two names were already present in the `0.13.13` sdist.
- astral-sh/uv#17032 (merged), “Move test support files out of `scripts/` into `test/`” — Moved the exact `built-by-uv` fixture from `scripts/packages` to `test/packages` and updated backend test paths. This accounts for the path difference between the two reports.
- astral-sh/uv#21918 (merged), “Use uncompressed editable wheels” — Introduced the compression test and its dependency on the repository fixture. Its production change concerns wheel compression. Both reported cases exit during fixture loading, before they inspect compression.

## Supporting evidence

- In `crates/uv-build-backend/src/lib.rs`, both test cases pass the same fixture path to their respective build function. In `crates/uv-build-backend/src/wheel.rs`, `build_wheel` and `build_editable` each parse the fixture’s `pyproject.toml` before returning a wheel. The compression assertions run after the build succeeds.
- The full `0.13.15` tag tracks `test/packages/built-by-uv/pyproject.toml`. The published PyPI source distributions for 0.13.12 through 0.13.15 contain the Rust test source and omit the `built-by-uv` fixture directory. Version 0.13.12 has the single compression test. Versions 0.13.13 through 0.13.15 have the two named cases.
- The earlier report in astral-sh/uv#16849 records the original fixture path and confirms its test run used the PyPI source distribution. The current report’s log establishes the missing path at runtime. Its exact source artifact and test invocation remain unconfirmed. The evidence comes from source and archive inspection.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests with authenticated gh. Literal searches covered both case names, editable_wheel_compression, the built-by-uv fixture, and NotFound and No such file or directory. Broader searches covered downstream Cargo tests, missing sdist test data, source checkouts, the build backend, and OpenIndiana or illumos. Checked release-era PR listings, backend file history, and PyPI sdists from 0.13.12 through 0.13.15. PR text search missed known matches and rate-limited some follow-ups, so PRs were also verified using file history, listings, and direct reads. Ruled out astral-sh/uv#23497, which split release jobs, and astral-sh/uv#21128 and astral-sh/uv#21146, which concern a virtual-environment diagnostic in a Gentoo test.
