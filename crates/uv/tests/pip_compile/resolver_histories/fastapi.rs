use anyhow::Result;
use assert_fs::prelude::*;
use uv_test::packse::PackseServer;
use uv_test::uv_snapshot;

use super::fixture;

/// The lower bound alone explains why this pin fails.
#[test]
fn starlette_below_all_supported_versions() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("fastapi.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("fastapi>=0.100,<0.116\nstarlette==0.20.4\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because fastapi>=0.100.0,<=0.106.0 depends on starlette>=0.27.0,<0.28.0 and fastapi==0.107.0 depends on starlette>=0.28.0,<0.29.0, we can conclude that fastapi>=0.100.0,<=0.107.0 depends on starlette>=0.27.0,<0.29.0.
             And because fastapi==0.108.0 depends on starlette>=0.29.0,<0.33.0, we can conclude that fastapi>=0.100.0,<=0.108.0 depends on starlette>=0.27.0,<0.33.0.
             And because fastapi>=0.109.0,<=0.109.1 depends on starlette>=0.35.0,<0.36.0 and fastapi>=0.109.2,<=0.110.0 depends on starlette>=0.36.3,<0.37.0, we can conclude that fastapi>=0.100.0,<=0.110.0 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0

             And because fastapi>=0.110.1,<=0.112.0 depends on starlette>=0.37.2,<0.38.0 and fastapi>=0.112.1,<=0.115.1 depends on starlette>=0.37.2,<0.39.0, we can conclude that fastapi>=0.100.0,<=0.115.1 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0
                 starlette>=0.37.2,<0.39.0

             And because fastapi==0.115.2 depends on starlette>=0.37.2,<0.41.0 and fastapi>=0.115.3,<=0.115.6 depends on starlette>=0.40.0,<0.42.0, we can conclude that fastapi>=0.100.0,<=0.115.6 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0
                 starlette>=0.37.2,<0.42.0

             And because fastapi>=0.115.7,<=0.115.9 depends on starlette>=0.40.0,<0.46.0 and fastapi>=0.115.10 depends on starlette>=0.40.0,<0.47.0, we can conclude that fastapi>=0.100.0 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0
                 starlette>=0.37.2,<0.47.0

             And because you require fastapi>=0.100 and starlette==0.20.4, we can conclude that your requirements are unsatisfiable.
    ");
    Ok(())
}

/// Some `fastapi` releases accept Starlette below this pin. Others accept versions above it.
#[test]
fn starlette_between_supported_versions() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("fastapi.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("fastapi>=0.100,<0.116\nstarlette==0.34.0\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because fastapi>=0.100.0,<=0.106.0 depends on starlette>=0.27.0,<0.28.0 and fastapi==0.107.0 depends on starlette>=0.28.0,<0.29.0, we can conclude that fastapi>=0.100.0,<=0.107.0 depends on starlette>=0.27.0,<0.29.0.
             And because fastapi==0.108.0 depends on starlette>=0.29.0,<0.33.0, we can conclude that fastapi>=0.100.0,<=0.108.0 depends on starlette>=0.27.0,<0.33.0.
             And because fastapi>=0.109.0,<=0.109.1 depends on starlette>=0.35.0,<0.36.0 and fastapi>=0.109.2,<=0.110.0 depends on starlette>=0.36.3,<0.37.0, we can conclude that fastapi>=0.100.0,<=0.110.0 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0

             And because fastapi>=0.110.1,<=0.112.0 depends on starlette>=0.37.2,<0.38.0 and fastapi>=0.112.1,<=0.115.1 depends on starlette>=0.37.2,<0.39.0, we can conclude that fastapi>=0.100.0,<=0.115.1 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0
                 starlette>=0.37.2,<0.39.0

             And because fastapi==0.115.2 depends on starlette>=0.37.2,<0.41.0 and fastapi>=0.115.3,<=0.115.6 depends on starlette>=0.40.0,<0.42.0, we can conclude that fastapi>=0.100.0,<=0.115.6 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0
                 starlette>=0.37.2,<0.42.0

             And because fastapi>=0.115.7,<=0.115.9 depends on starlette>=0.40.0,<0.46.0 and fastapi>=0.115.10 depends on starlette>=0.40.0,<0.47.0, we can conclude that fastapi>=0.100.0 depends on one of:
                 starlette>=0.27.0,<0.33.0
                 starlette>=0.35.0,<0.36.0
                 starlette>=0.36.3,<0.37.0
                 starlette>=0.37.2,<0.47.0

             And because you require fastapi>=0.100 and starlette==0.34.0, we can conclude that your requirements are unsatisfiable.
    ");
    Ok(())
}

/// The first version after the gap works if uv backtracks far enough.
#[test]
fn starlette_supported_by_older_fastapi() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("fastapi.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("fastapi>=0.100,<0.116\nstarlette==0.35.0\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in
    fastapi==0.109.1
        # via -r requirements.in
    starlette==0.35.0
        # via
        #   -r requirements.in
        #   fastapi

    ----- stderr -----
    Resolved 2 packages in [TIME]
    ");
    Ok(())
}

/// The complete index has a compatible release. The default index strategy stops at the stale mirror.
#[test]
fn compatible_release_on_a_later_index() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let mut packages = fixture::packages(include_str!("fastapi.toml"))?;
    let complete = PackseServer::from_packages(&packages);
    let name = "fastapi".parse()?;
    let mut releases = packages.remove(&name).expect("fixture contains fastapi");
    let last_mirrored = "0.108.0".parse()?;
    releases
        .versions
        .retain(|version, _| *version <= last_mirrored);
    let mirror = PackseServer::from_packages(&[(name, releases)].into());

    context
        .temp_dir
        .child("requirements.in")
        .write_str("fastapi>=0.100,<0.116\nstarlette==0.35.0\n")?;
    let mut compile = context.pip_compile();
    compile
        .arg("requirements.in")
        .arg("--index")
        .arg(format!("mirror={}", mirror.index_url()))
        .arg("--default-index")
        .arg(complete.index_url());

    uv_snapshot!(context.filters(), &mut compile, @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because fastapi>=0.100.0,<=0.106.0 depends on starlette>=0.27.0,<0.28.0 and fastapi==0.107.0 depends on starlette>=0.28.0,<0.29.0, we can conclude that fastapi>=0.100.0,<=0.107.0 depends on starlette>=0.27.0,<0.29.0.
             And because fastapi>=0.108.0 depends on starlette>=0.29.0,<0.33.0, we can conclude that fastapi>=0.100.0 depends on starlette>=0.27.0,<0.33.0.
             And because you require fastapi>=0.100 and starlette==0.35.0, we can conclude that your requirements are unsatisfiable.
    ");

    uv_snapshot!(context.filters(), compile.args(["--index-strategy", "unsafe-best-match"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in --index-strategy unsafe-best-match
    fastapi==0.109.1
        # via -r requirements.in
    starlette==0.35.0
        # via
        #   -r requirements.in
        #   fastapi

    ----- stderr -----
    Resolved 2 packages in [TIME]
    ");

    Ok(())
}
