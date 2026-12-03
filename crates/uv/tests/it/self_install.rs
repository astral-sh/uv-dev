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
        .env("CARGO_HOME", bin.path())
        .env("UV_NO_MODIFY_PATH", "1")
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
    let receipt: serde_json::Value = serde_json::from_str(&context.read("bin/.uv-receipt.json"))?;
    assert_eq!(receipt["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(receipt["provider"]["source"], "uv");
    assert_eq!(receipt["modify_path"], false);
    Ok(())
}

#[cfg(unix)]
#[test]
fn configure_shell_profiles() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]);
    let home = context.temp_dir.child("home");
    let bin = home.child("tool bin");
    let config = context.temp_dir.child("config");
    let rc = home.child(".bashrc");
    rc.write_binary(b"# user \xff\n")?;
    let mut cmd = context.command();
    cmd.args(["self", "install", "--install-dir"])
        .arg(bin.path())
        .env("HOME", home.path())
        .env("ZDOTDIR", home.path())
        .env("XDG_CONFIG_HOME", config.path())
        .env("AXOUPDATER_CONFIG_PATH", config.path())
        .env_remove("UV_NO_MODIFY_PATH")
        .env_remove("GITHUB_PATH");
    for _ in 0..2 {
        let output = cmd.output()?;
        assert!(output.status.success(), "{output:?}");
    }
    assert_eq!(
        fs_err::read(rc.path())?,
        b"# user \xff\n\n. \"$HOME/tool bin/env\"\n"
    );
    config
        .child("fish/conf.d/uv.env.fish")
        .assert("\nsource \"$HOME/tool bin/env.fish\"\n");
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
        .env("UV_NO_MODIFY_PATH", "1")
        .env("AXOUPDATER_CONFIG_PATH", config.path()), @r"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Cannot replace `[TEMP_DIR]/bin/uvx`: expected an executable file
    ");
    uv.assert("previous");
    bin.child(".uv-receipt.json")
        .assert(predicates::path::missing());
    Ok(())
}

/// A shared receipt for a one-executable release authorizes removal of uv alone.
#[test]
fn uninstall_legacy_receipt() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]);
    let bin = context.temp_dir.child("bin");
    bin.create_dir_all()?;
    let uv = bin.child(format!("uv{}", std::env::consts::EXE_SUFFIX));
    fs_err::copy(uv_test::get_bin!(), uv.path())?;
    let companion = bin.child(format!("uvx{}", std::env::consts::EXE_SUFFIX));
    companion.write_str("another tool")?;
    let config = context.temp_dir.child("config");
    let receipt = config.child("uv-receipt.json");
    let mut data = serde_json::json!({
        "install_prefix": bin.path(),
        "version": env!("CARGO_PKG_VERSION"),
        "provider": { "source": "cargo-dist", "version": "0.23.0" },
        "source": { "release_type": "github", "owner": "astral-sh", "name": "uv", "app_name": "uv" },
        "binaries": ["uv", "../outside"]
    });
    let uninstall = || {
        let mut cmd = context.external_command(uv.path());
        cmd.args(["self", "uninstall"])
            .env("AXOUPDATER_CONFIG_PATH", config.path());
        cmd
    };
    let outside = context.temp_dir.child("outside");
    outside.write_str("other")?;
    receipt.write_str(&data.to_string())?;
    let failure = uninstall().output()?;
    assert!(!failure.status.success());
    assert!(
        String::from_utf8(failure.stderr)?
            .contains("Expected a filename in the executable inventory")
    );
    outside.assert("other");
    data["binaries"] = serde_json::json!(["uv"]);
    receipt.write_str(&data.to_string())?;
    uv_snapshot!(context.filters(), uninstall(), @r"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled uv from [TEMP_DIR]/bin
    ");
    receipt.assert(predicates::path::missing());
    uv.assert(predicates::path::missing());
    companion.assert("another tool");
    Ok(())
}
