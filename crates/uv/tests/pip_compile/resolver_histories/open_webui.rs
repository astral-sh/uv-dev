//! Across these releases, `open-webui` pins five different versions of Chroma.
//! All five require `onnxruntime>=1.14.1`. The Faster Whisper versions that
//! `open-webui` pins require `onnxruntime>=1.14,<2`.
//!
//! The [wheel-tag failure report](https://github.com/astral-sh/uv/issues/8280)
//! does not specify a target. These tests use CPython on macOS arm64. uv ignores
//! the upper bound in `open-webui`'s `Requires-Python`, so the 3.13 resolution
//! reaches the transitive wheel failure.
//!
//! Version lists come from PyPI's Simple API, keeping all wheels uploaded by
//! 2024-10-17 04:09:19 UTC. Each release keeps its `Requires-Python` and the
//! `Requires-Dist` entries from the wheel metadata that refer to these four
//! packages. The report's additional `requests[socks]` input has no edges to
//! these packages and is omitted.
//!
//! For ONNX Runtime 1.14 onward, retain one wheel per Python/ABI tag pair so
//! the hint can list all available ABIs. Prefer macOS arm64 or universal2,
//! then other macOS wheels, breaking ties by tag. Older releases are outside
//! both dependency ranges, so retain just the lexicographically first wheel
//! tag per release to keep the full version listing.

use anyhow::Result;
use assert_fs::prelude::*;

use uv_test::uv_snapshot;

use super::fixture;

/// None of the ONNX Runtime wheels has the requested ABI.
#[test]
fn transitive_wheel_missing_across_open_webui_releases() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("open_webui.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("open-webui")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--python").arg("3.12")
        .arg("--python-platform").arg("aarch64-apple-darwin")
        .arg("--python-version").arg("3.13")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because onnxruntime>=1.14.1 has no wheels with a matching Python ABI tag (e.g., `cp313`) and all of:
                 chromadb>=0.4.24,<=0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
             depend on onnxruntime>=1.14.1, we can conclude that all of:
                 chromadb>=0.4.24,<=0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
              cannot be used.
             And because open-webui>=0.3.13,<=0.3.30 depends on chromadb==0.5.5 and only the following versions of open-webui are available:
                 open-webui<=0.3.30
                 open-webui>=0.3.31.dev1
             we can conclude that open-webui>=0.3.13,<0.3.31.dev1 cannot be used. (1)

             Because onnxruntime>=1.14.1 has no wheels with a matching Python ABI tag (e.g., `cp313`) and all of:
                 chromadb>=0.4.24,<=0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
             depend on onnxruntime>=1.14.1, we can conclude that all of:
                 chromadb>=0.4.24,<=0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
              cannot be used.
             And because open-webui>=0.3.31.dev1 depends on chromadb==0.5.9, we can conclude that open-webui>=0.3.31.dev1 cannot be used.
             And because we know from (1) that open-webui>=0.3.13,<0.3.31.dev1 cannot be used, we can conclude that open-webui>=0.3.13 cannot be used. (2)

             Because onnxruntime>=1.14.1 has no wheels with a matching Python ABI tag (e.g., `cp313`) and all of:
                 chromadb>=0.4.24,<=0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
             depend on onnxruntime>=1.14.1, we can conclude that all of:
                 chromadb>=0.4.24,<=0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
              cannot be used.
             And because open-webui<=0.1.125 depends on chromadb==0.4.24, we can conclude that open-webui<=0.1.125 cannot be used.
             And because we know from (2) that open-webui>=0.3.13 cannot be used, we can conclude that all of:
                 open-webui<=0.1.125
                 open-webui>=0.3.13
              cannot be used.
             And because only the following versions of open-webui are available:
                 open-webui<=0.1.125
                 open-webui>=0.2.0
             we can conclude that all of:
                 open-webui<0.2.0
                 open-webui>=0.3.13
              cannot be used. (3)

             Because onnxruntime>=1.14.1 has no wheels with a matching Python ABI tag (e.g., `cp313`) and all of:
                 chromadb==0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
             depend on onnxruntime>=1.14.1, we can conclude that all of:
                 chromadb==0.5.0
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
              cannot be used.
             And because open-webui>=0.2.0,<=0.3.10 depends on chromadb==0.5.0, we can conclude that open-webui>=0.2.0,<=0.3.10 cannot be used.
             And because we know from (3) that all of:
                 open-webui<0.2.0
                 open-webui>=0.3.13
              cannot be used, we can conclude that all of:
                 open-webui<=0.3.10
                 open-webui>=0.3.13
              cannot be used.
             And because only the following versions of open-webui are available:
                 open-webui<=0.3.10
                 open-webui==0.3.12
                 open-webui>=0.3.13
             we can conclude that all of:
                 open-webui<0.3.12
                 open-webui>0.3.12
              cannot be used. (4)

             Because onnxruntime>=1.14.1 has no wheels with a matching Python ABI tag (e.g., `cp313`) and all of:
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
             depend on onnxruntime>=1.14.1, we can conclude that all of:
                 chromadb>=0.5.4,<=0.5.5
                 chromadb==0.5.9
              cannot be used.
             And because open-webui==0.3.12 depends on chromadb==0.5.4, we can conclude that open-webui==0.3.12 cannot be used.
             And because we know from (4) that all of:
                 open-webui<0.3.12
                 open-webui>0.3.12
              cannot be used, we can conclude that all versions of open-webui cannot be used.
             And because you require open-webui, we can conclude that your requirements are unsatisfiable.

    hint: You require CPython 3.13 (`cp313`), but we only found wheels for `onnxruntime` (v1.19.2) with the following Python ABI tags: `cp38`, `cp39`, `cp310`, `cp311`, `cp312`
    ");

    Ok(())
}

/// Changing only the target Python lets both dependency paths use the same ONNX Runtime wheel.
#[test]
fn open_webui_with_matching_transitive_wheel() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("open_webui.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("open-webui")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--python").arg("3.12")
        .arg("--python-platform").arg("aarch64-apple-darwin")
        .arg("--python-version").arg("3.11")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in --python 3.12 --python-platform aarch64-apple-darwin --python-version 3.11
    chromadb==0.5.9
        # via open-webui
    faster-whisper==1.0.3
        # via open-webui
    onnxruntime==1.19.2
        # via
        #   chromadb
        #   faster-whisper
    open-webui==0.3.32
        # via -r requirements.in

    ----- stderr -----
    Resolved 4 packages in [TIME]
    ");

    Ok(())
}
