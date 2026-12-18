//! Small release histories that distinguish alternative paths to an unavailable wheel.

use anyhow::Result;
use assert_fs::prelude::*;
use indoc::formatdoc;
use uv_test::uv_snapshot;

use super::fixture;

const ROUTES: &str = r#"
app = [
    { versions = "1", requires = ["left==1"] },
    { versions = "1.1", requires = ["left==2"] },
    { versions = "1.2", requires = ["right==1"] },
]
left = [
    { versions = "1", requires = ["leaf>=2"] },
    { versions = "2", requires = ["leaf<2"] },
]
right = [{ versions = "1", requires = ["leaf>=2.0"] }]
leaf = [
    { versions = "1", wheel-tags = ["py3-none-win_amd64"] },
    { versions = "2", wheel-tags = ["py2-none-any"] },
]
"#;

/// The first and last releases need the same wheel even though their dependencies spell the
/// lower bound differently. The intervening release needs a different wheel.
#[test]
fn different_pins_and_targets() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(ROUTES)?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("app==1.*")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--python").arg("3.12")
        .arg("--python-platform").arg("aarch64-apple-darwin")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: You require app==1.* for CPython 3.12 on macOS aarch64.
             These dependency failures rule out every matching app release.

             Every release in this table requires leaf>=2 through the pinned dependency shown below.
             For that requirement, uv found no usable wheel matching the target Python tags (e.g., `cp312`).

               app releases  Pinned dependency
               1             left==1
               1.2           right==1

             Every release in this table pins a version of left that requires leaf<2.
             For that requirement, uv found no usable wheel matching the target platform (e.g., `macosx_13_0_arm64`).

               app releases  left
               1.1           2

    hint: You require CPython 3.12 (`cp312`), but we only found wheels for `leaf` (v2) with the following Python implementation tag: `py2`
    hint: Wheels are available for `leaf` (v1) on the following platform: `win_amd64`
    ");

    Ok(())
}

/// A yanked release beyond the pins means there is another reason the request failed.
#[test]
fn wheel_failure_does_not_explain_yanked_application() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(
        r#"
        app = [
            { versions = "1", requires = ["middle==1"] },
            { versions = "2", requires = ["middle==2"] },
            { versions = "3", yanked = "missing files" },
        ]
        middle = [{ versions = "1 2", requires = ["leaf"] }]
        leaf = [{ versions = "1", wheel-tags = ["py2-none-any"] }]
    "#,
    )?;
    context.temp_dir.child("requirements.in").write_str("app")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--python").arg("3.12")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because leaf==1 has no wheels with a matching Python implementation tag (e.g., `cp312`) and only leaf==1 is available, we can conclude that all versions of leaf cannot be used.
             And because all versions of middle depend on leaf, we can conclude that all versions of middle cannot be used.
             And because app<=1 depends on middle==1 and only the following versions of app are available:
                 app<=1
                 app>=2
             we can conclude that app<2 cannot be used. (1)

             Because leaf==1 has no wheels with a matching Python implementation tag (e.g., `cp312`) and only leaf==1 is available, we can conclude that all versions of leaf cannot be used.
             And because middle>=2 depends on leaf and app==2 depends on middle==2, we can conclude that app==2 cannot be used.
             And because we know from (1) that app<2 cannot be used, we can conclude that app<=2 cannot be used.
             And because only the following versions of app are available:
                 app<=2
                 app==3
             we can conclude that all of:
                 app<3
                 app>3
              cannot be used.
             And because app==3 was yanked (reason: missing files) and you require app, we can conclude that your requirements are unsatisfiable.

    hint: You require CPython 3.12 (`cp312`), but we only found wheels for `leaf` (v1) with the following Python implementation tag: `py2`
    ");

    Ok(())
}

/// Every pin stays visible even when `RUST_LOG` filters out debug output.
#[test]
fn many_pins_share_one_failure() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(
        r#"
        app = [
            { versions = "1", requires = ["middle==11"] },
            { versions = "2", requires = ["middle==12"] },
            { versions = "3", requires = ["middle==13"] },
            { versions = "4", requires = ["middle==14"] },
            { versions = "5", requires = ["middle==15"] },
            { versions = "6", requires = ["middle==16"] },
            { versions = "7", requires = ["middle==17"] },
            { versions = "8", requires = ["middle==18"] },
            { versions = "9", requires = ["middle==19"] },
        ]
        middle = [{ versions = "11 12 13 14 15 16 17 18 19", requires = ["leaf~=1.0"] }]
        leaf = [{ versions = "1", wheel-tags = ["py2-none-any"] }]
        "#,
    )?;
    context.temp_dir.child("requirements.in").write_str("app")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .env("RUST_LOG", "warn").arg("-v")
        .arg("requirements.in")
        .arg("--python").arg("3.12")
        .arg("--python-platform").arg("aarch64-apple-darwin")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: You require app for CPython 3.12 on macOS aarch64.
             Every matching release pins a version of middle that requires leaf~=1.0.
             For that requirement, uv found no usable wheel matching the target Python tags (e.g., `cp312`).

               app releases  middle
               1             11
               2             12
               3             13
               4             14
               5             15
               6             16
               7             17
               8             18
               9             19

    hint: You require CPython 3.12 (`cp312`), but we only found wheels for `leaf` (v1) with the following Python implementation tag: `py2`
    ");

    Ok(())
}

/// The default index has a release that needs no wheel dependency at all.
#[test]
fn later_index_has_a_release_without_the_pin() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let first = fixture::server(
        r#"
        app = [
            { versions = "1", requires = ["middle==1"] },
            { versions = "2", requires = ["middle==2"] },
        ]
        middle = [{ versions = "1 2", requires = ["leaf"] }]
        leaf = [{ versions = "1", wheel-tags = ["py2-none-any"] }]
        "#,
    )?;
    let later = fixture::server(r#"app = [{ versions = "3" }]"#)?;
    context.temp_dir.child("requirements.in").write_str("app")?;

    let mut compile = context.pip_compile();
    compile
        .arg("requirements.in")
        .arg("--python")
        .arg("3.12")
        .arg("--index")
        .arg(first.index_url())
        .arg("--default-index")
        .arg(later.index_url());

    uv_snapshot!(context.filters(), &mut compile, @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because leaf==1 has no wheels with a matching Python implementation tag (e.g., `cp312`) and only leaf==1 is available, we can conclude that all versions of leaf cannot be used.
             And because all versions of middle depend on leaf, we can conclude that all versions of middle cannot be used.
             And because app<=1 depends on middle==1 and only the following versions of app are available:
                 app<=1
                 app>=2
             we can conclude that app<2 cannot be used. (1)

             Because leaf==1 has no wheels with a matching Python implementation tag (e.g., `cp312`) and only leaf==1 is available, we can conclude that all versions of leaf cannot be used.
             And because middle>=2 depends on leaf and app>=2 depends on middle==2, we can conclude that app>=2 cannot be used.
             And because we know from (1) that app<2 cannot be used, we can conclude that all versions of app cannot be used.
             And because you require app, we can conclude that your requirements are unsatisfiable.

    hint: `leaf` was found on http://[LOCALHOST]/simple/, but not at the requested version (leaf==1). A compatible version may be available on a subsequent index (e.g., http://[LOCALHOST]/simple/). By default, uv will only consider versions that are published on the first index that contains a given package, to avoid dependency confusion attacks. If all indexes are equally trusted, use `--index-strategy unsafe-best-match` to consider all versions from all indexes, regardless of the order in which they were defined.
    hint: You require CPython 3.12 (`cp312`), but we only found wheels for `leaf` (v1) with the following Python implementation tag: `py2`
    hint: `app` was found on http://[LOCALHOST]/simple/, but not at the requested version (app>1,<2). A compatible version may be available on a subsequent index (e.g., http://[LOCALHOST]/simple/). By default, uv will only consider versions that are published on the first index that contains a given package, to avoid dependency confusion attacks. If all indexes are equally trusted, use `--index-strategy unsafe-best-match` to consider all versions from all indexes, regardless of the order in which they were defined.
    ");
    uv_snapshot!(context.filters(), compile.args(["--index-strategy", "unsafe-best-match"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in --python 3.12 --index-strategy unsafe-best-match
    app==3
        # via -r requirements.in

    ----- stderr -----
    Resolved 1 package in [TIME]
    ");

    Ok(())
}

/// The Torch backend routes `torch` to a second index without adding a configured search index.
#[test]
fn backend_routes_wheel_to_another_index() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let registry = fixture::server(
        r#"
        app = [
            { versions = "1", requires = ["middle==1"] },
            { versions = "2", requires = ["middle==2"] },
        ]
        middle = [{ versions = "1 2", requires = ["torch"] }]
        "#,
    )?;
    let cpu = fixture::server(r#"torch = [{ versions = "1", wheel-tags = ["py2-none-any"] }]"#)?;
    context.temp_dir.child("requirements.in").write_str("app")?;

    // The proxy serves the CPU index locally. Its upstream is explicit so only the backend
    // can direct an implicit lookup there.
    let index = cpu.index_url();
    let files = cpu.file_url("");
    context.temp_dir.child("uv.toml").write_str(&formatdoc!(
        r#"
            preview-features = ["proxy-index"]

            [[index]]
            name = "cpu"
            url = "https://download.pytorch.org/whl/cpu"
            artifact-base-url = "https://download.pytorch.org/whl/cpu/"
            explicit = true

            [[proxy-index]]
            name = "mirror"
            url = "{index}"
            artifact-base-url = "{files}"
            proxy-for = "cpu"
        "#
    ))?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(registry.index_url())
        .arg("--torch-backend").arg("cpu"), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because torch==1 has no wheels with a matching Python implementation tag (e.g., `cp312`) and only torch==1 is available, we can conclude that all versions of torch cannot be used.
             And because all versions of middle depend on torch, we can conclude that all versions of middle cannot be used.
             And because app<=1 depends on middle==1 and only the following versions of app are available:
                 app<=1
                 app>=2
             we can conclude that app<2 cannot be used. (1)

             Because torch==1 has no wheels with a matching Python implementation tag (e.g., `cp312`) and only torch==1 is available, we can conclude that all versions of torch cannot be used.
             And because middle>=2 depends on torch and app>=2 depends on middle==2, we can conclude that app>=2 cannot be used.
             And because we know from (1) that app<2 cannot be used, we can conclude that all versions of app cannot be used.
             And because you require app, we can conclude that your requirements are unsatisfiable.

    hint: You require CPython 3.12 (`cp312`), but we only found wheels for `torch` (v1) with the following Python implementation tag: `py2`
    ");

    Ok(())
}
