use anyhow::Result;
use assert_fs::prelude::*;
use uv_test::uv_snapshot;

#[test]
fn install_standalone_distribution() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[])
        .with_filter((regex::escape(env!("CARGO_PKG_VERSION")), "[VERSION]"));
    let bin = context.temp_dir.child("bin");
    let config = context.temp_dir.child("config");
    uv_snapshot!(context.filters(), context.command()
        .args(["self", "install", "--install-dir"])
        .arg(bin.path())
        .env("AXOUPDATER_CONFIG_PATH", config.path()), @r"
    exit_code: 0 (success)
    ----- stderr -----
    Installed uv [VERSION] to [TEMP_DIR]/bin
    ");
    let uv = bin.child(format!("uv{}", std::env::consts::EXE_SUFFIX));
    uv_snapshot!(context.filters(), context.external_command(uv.path()).args(["self", "version", "--short"]), @r"
    exit_code: 0 (success)
    ----- stdout -----
    [VERSION]
    ");
    bin.child(format!("uvx{}", std::env::consts::EXE_SUFFIX))
        .assert(predicates::path::is_file());
    #[cfg(windows)]
    bin.child("uvw.exe").assert(predicates::path::is_file());
    let receipt: serde_json::Value = serde_json::from_str(&context.read("config/uv-receipt.json"))?;
    assert_eq!(receipt["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(receipt["provider"]["source"], "uv");
    assert_eq!(receipt["modify_path"], false);
    Ok(())
}

/// Failure after replacing `uv` must restore the original executable and receipt.
#[test]
fn occupied_companion_path() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]).with_filter((r"uvx\.exe", "uvx"));
    let bin = context.temp_dir.child("bin");
    let config = context.temp_dir.child("config");
    let uv = bin.child(format!("uv{}", std::env::consts::EXE_SUFFIX));
    uv.write_str("previous")?;
    bin.child(format!("uvx{}", std::env::consts::EXE_SUFFIX))
        .create_dir_all()?;
    uv_snapshot!(context.filters(), context.command().args(["self", "install", "--install-dir"])
        .arg(bin.path())
        .env("AXOUPDATER_CONFIG_PATH", config.path()), @r"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Cannot replace `[TEMP_DIR]/bin/uvx`: expected an executable file
    ");
    uv.assert("previous");
    config
        .child("uv-receipt.json")
        .assert(predicates::path::missing());
    Ok(())
}
