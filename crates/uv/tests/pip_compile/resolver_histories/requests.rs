use anyhow::Result;
use assert_fs::prelude::*;
use uv_static::EnvVars;
use uv_test::uv_snapshot;

use super::fixture;

/// Two releases were yanked. The remaining releases reject the urllib3 pin.
#[test]
fn requests_releases_with_distinct_rejections() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("requests.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("requests>=2.20\nurllib3==1.20\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: The eligible releases matching requests>=2.20 require urllib3>=1.21.1,<3, which rules out the requested urllib3==1.20.
             requests 2.32.0 and 2.32.1 were yanked (reason: Yanked due to conflicts with CVE-2024-35195 mitigation).
    ");

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url())
        .arg("-v")
        .env(EnvVars::RUST_LOG, "uv_resolver::error=debug"), @"
    exit_code: 1 (failure)
    ----- stderr -----
    DEBUG Candidates considered
    requests 2.20.0 through 2.21.0 require urllib3>=1.21.1,<1.25.
    requests 2.22.0 through 2.24.0 require urllib3>=1.21.1,!=1.25.0,!=1.25.1,<1.26.
    requests 2.25.0 through 2.29.0 require urllib3>=1.21.1,<1.27.
    requests 2.30.0 and 2.31.0 require urllib3>=1.21.1,<3.
    requests 2.32.0 and 2.32.1 were yanked (reason: Yanked due to conflicts with CVE-2024-35195 mitigation).
    requests 2.32.2 and 2.32.3 require urllib3>=1.21.1,<3.
    error: No solution found when resolving dependencies
      cause: The eligible releases matching requests>=2.20 require urllib3>=1.21.1,<3, which rules out the requested urllib3==1.20.
             requests 2.32.0 and 2.32.1 were yanked (reason: Yanked due to conflicts with CVE-2024-35195 mitigation).
    ");
    Ok(())
}

/// Both bounds matter. The next release is also yanked.
#[test]
fn one_yank_between_requests_releases() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("requests.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("requests>=2.32.0,<2.32.1\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because requests==2.32.0 was yanked (reason: Yanked due to conflicts with CVE-2024-35195 mitigation) and only the following versions of requests are available:
                 requests<=2.32.0
                 requests>=2.32.1
             we can conclude that requests>=2.32.0,<2.32.1 cannot be used.
             And because you require requests>=2.32.0,<2.32.1, we can conclude that your requirements are unsatisfiable.
    ");
    Ok(())
}

/// The wider range admits both yanked releases.
#[test]
fn two_yanks_between_requests_releases() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("requests.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("requests>=2.32.0,<2.32.2\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because requests==2.32.0 was yanked (reason: Yanked due to conflicts with CVE-2024-35195 mitigation) and only the following versions of requests are available:
                 requests<=2.32.0
                 requests>=2.32.1
             we can conclude that requests>=2.32.0,<2.32.1 cannot be used.
             And because requests==2.32.1 was yanked (reason: Yanked due to conflicts with CVE-2024-35195 mitigation), we can conclude that requests>=2.32.0,<=2.32.1 cannot be used.
             And because only the following versions of requests are available:
                 requests<=2.32.1
                 requests>=2.32.2
             and you require requests>=2.32.0,<2.32.2, we can conclude that your requirements are unsatisfiable.
    ");
    Ok(())
}

/// The next patch is the first in this range that can be installed.
#[test]
fn first_requests_release_after_the_yanks() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("requests.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("requests>=2.32.0,<2.32.3\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in
    requests==2.32.2
        # via -r requirements.in
    urllib3==2.4.0
        # via requests

    ----- stderr -----
    Resolved 2 packages in [TIME]
    ");
    Ok(())
}

/// An exact pin permits the yanked release. Its declared urllib3 bound extends up to <3.
#[test]
fn yanked_requests_supports_newer_urllib3() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = fixture::server(include_str!("requests.toml"))?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("requests==2.32.1\nurllib3==2.2.1\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in
    requests==2.32.1
        # via -r requirements.in
    urllib3==2.2.1
        # via
        #   -r requirements.in
        #   requests

    ----- stderr -----
    Resolved 2 packages in [TIME]
    warning: `requests==2.32.1` is yanked (reason: "Yanked due to conflicts with CVE-2024-35195 mitigation ")
    "#);
    Ok(())
}
