use anyhow::Result;
use assert_cmd::assert::OutputAssertExt;
use assert_fs::fixture::{FileWriteBin, FileWriteStr, PathChild};

use uv_static::EnvVars;

use uv_test::{packse::WheelBuilder, uv_snapshot};

#[test]
fn tool_uninstall() {
    let context = uv_test::test_context_with_versions!(&["3.12"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `black`
    context
        .tool_install()
        .arg("black==24.2.0")
        .assert()
        .success();

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("black"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 2 executables: black, blackd
    ");

    assert!(context.temp_dir.child("tools/.lock").is_file());

    // After uninstalling the tool, it shouldn't be listed.
    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stderr -----
    No tools installed
    ");

    // After uninstalling the tool, we should be able to reinstall it.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("black==24.2.0")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 6 packages in [TIME]
    Installed 6 packages in [TIME]
     + black==24.2.0
     + click==8.1.7
     + mypy-extensions==1.0.0
     + packaging==24.0
     + pathspec==0.12.1
     + platformdirs==4.2.0
    Installed 2 executables: black, blackd
    ");
}

/// Files beside the tools directory must survive removal of the last tool, even if no other
/// directories remain in the parent.
#[test]
fn tool_uninstall_preserves_parent_files() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&["3.12"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("data/tools");
    context
        .temp_dir
        .child("data/uv.toml")
        .write_str("# User configuration\n")?;
    context
        .temp_dir
        .child("data/keep.txt")
        .write_str("Unrelated file\n")?;

    context
        .tool_install()
        .arg("ruff==0.3.4")
        .env(EnvVars::UV_TOOL_DIR, tool_dir.as_os_str())
        .assert()
        .success();

    uv_snapshot!(context.filters(), context.tool_uninstall()
        .arg("ruff")
        .env(EnvVars::UV_TOOL_DIR, tool_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 1 executable: ruff
    ");

    assert_eq!(context.read("data/uv.toml"), "# User configuration\n");
    assert_eq!(context.read("data/keep.txt"), "Unrelated file\n");
    assert!(tool_dir.child(".lock").is_file());

    Ok(())
}

/// Uninstalling all tools must preserve parent files when no tools are installed.
#[test]
fn tool_uninstall_all_empty_preserves_parent_files() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]).with_tool_dirs();
    let tool_dir = context.temp_dir.child("data/tools");
    context
        .temp_dir
        .child("data/uv.toml")
        .write_str("# User configuration\n")?;

    uv_snapshot!(context.filters(), context.tool_uninstall()
        .arg("--all")
        .env(EnvVars::UV_TOOL_DIR, tool_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to uninstall
    ");

    assert_eq!(context.read("data/uv.toml"), "# User configuration\n");
    assert!(tool_dir.child(".lock").is_file());

    Ok(())
}

#[test]
fn tool_uninstall_multiple_names() {
    let context = uv_test::test_context_with_versions!(&["3.12"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();

    // Install `black`
    context
        .tool_install()
        .arg("black==24.2.0")
        .assert()
        .success();

    context.tool_install().arg("ruff==0.3.4").assert().success();

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("black").arg("ruff"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 3 executables: black, blackd, ruff
    ");

    // After uninstalling the tool, it shouldn't be listed.
    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stderr -----
    No tools installed
    ");
}

#[test]
fn tool_uninstall_not_installed() {
    let context = uv_test::test_context_with_versions!(&[])
        .with_filtered_exe_suffix()
        .with_tool_dirs();

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("black"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: `black` is not installed
    ");
}

#[test]
fn tool_uninstall_missing_receipt() {
    let context = uv_test::test_context_with_versions!(&["3.12"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");

    // Install `black`
    context
        .tool_install()
        .arg("black==24.2.0")
        .assert()
        .success();

    fs_err::remove_file(tool_dir.join("black").join("uv-receipt.toml")).unwrap();

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("black"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed dangling environment for `black`
    ");
}

#[test]
fn tool_uninstall_multiple_names_with_missing_receipt() {
    let context = uv_test::test_context_with_versions!(&["3.12"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");

    // Install `black`
    context
        .tool_install()
        .arg("black==24.2.0")
        .assert()
        .success();

    context.tool_install().arg("ruff==0.3.4").assert().success();

    fs_err::remove_file(tool_dir.join("black").join("uv-receipt.toml")).unwrap();

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("black").arg("ruff"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed dangling environment for `black`
    Uninstalled 1 executable: ruff
    ");

    // After uninstalling both tools, neither should be listed.
    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stderr -----
    No tools installed
    ");
}

#[test]
fn tool_uninstall_all_missing_receipt() {
    let context = uv_test::test_context_with_versions!(&["3.12"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");

    // Install `black`
    context
        .tool_install()
        .arg("black==24.2.0")
        .assert()
        .success();

    fs_err::remove_file(tool_dir.join("black").join("uv-receipt.toml")).unwrap();

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("--all"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed dangling environment for `black`
    ");
}

/// Two tools can ship byte-identical scripts. Taking one over with `--force` must
/// not let the original tool's stale receipt remove the replacement on uninstall.
#[test]
fn tool_uninstall_after_executable_takeover() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"original".parse()?, &"1.0".parse()?)
        .files(&[("original-1.0.data/scripts/fmt", "shared script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"replacement".parse()?, &"1.0".parse()?)
        .files(&[("replacement-1.0.data/scripts/fmt", "shared script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;

    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "original"])
        .assert()
        .success();
    context
        .tool_install()
        .args([
            "--force",
            "--no-index",
            "--find-links",
            "wheels",
            "replacement",
        ])
        .assert()
        .success();
    uv_snapshot!(context.filters(), context.tool_uninstall().arg("original"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed environment for `original`
    ");
    assert_eq!(context.read("bin/fmt"), "shared script");

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("replacement"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 1 executable: fmt
    ");
    assert!(
        fs_err::symlink_metadata(context.temp_dir.join("bin/fmt"))
            .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
    );
    Ok(())
}

/// An entry in the receipt may now be a user-provided script.
#[test]
fn tool_uninstall_replaced_launcher() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    context
        .tool_install()
        .arg("--offline")
        .arg(
            context
                .workspace_root
                .join("test/links/simple_launcher-0.1.0-py3-none-any.whl"),
        )
        .assert()
        .success();

    let command = context
        .temp_dir
        .child("bin")
        .child(format!("simple_launcher{}", std::env::consts::EXE_SUFFIX));
    fs_err::remove_file(command.path())?;
    command.write_str("my launcher")?;

    uv_snapshot!(context.filters(), context.tool_uninstall().arg("--all"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed environment for `simple-launcher`
    ");
    assert_eq!(fs_err::read_to_string(command.path())?, "my launcher");
    assert!(!context.temp_dir.child("tools/simple-launcher").exists());
    Ok(())
}

/// Older Windows installations can copy through symlinks. Each link can be
/// removed independently, but the shared file must survive while a link needs it.
#[cfg(windows)]
#[test]
fn tool_uninstall_linked_copy() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"first".parse()?, &"1.0".parse()?)
        .files(&[("first-1.0.data/scripts/fmt", "shared script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"second".parse()?, &"1.0".parse()?)
        .files(&[("second-1.0.data/scripts/fmt", "shared script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"third".parse()?, &"1.0".parse()?)
        .files(&[("third-1.0.data/scripts/format", "shared script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "first"])
        .assert()
        .success();
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "second"])
        .env(EnvVars::UV_TOOL_BIN_DIR, context.temp_dir.join("alternate"))
        .assert()
        .success();
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "third"])
        .env(EnvVars::UV_TOOL_BIN_DIR, context.temp_dir.join("alternate"))
        .assert()
        .success();
    let copy = context.temp_dir.join("bin/fmt");
    let launcher = context.temp_dir.join("alternate/fmt");
    fs_err::remove_file(&launcher)?;
    if let Err(error) = fs_err::os::windows::fs::symlink_file(&copy, &launcher) {
        // Creating symlinks can require privileges unavailable to the test runner.
        if error.raw_os_error() == Some(1314) {
            return Ok(());
        }
        return Err(error.into());
    }
    let other = context.temp_dir.join("alternate/format");
    fs_err::remove_file(&other)?;
    fs_err::os::windows::fs::symlink_file(&copy, &other)?;
    uv_snapshot!(context.filters(), context.tool_uninstall().arg("first"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed environment for `first`
    ");
    assert_eq!(fs_err::read_to_string(&launcher)?, "shared script");
    uv_snapshot!(context.filters(), context.tool_uninstall().arg("second"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 1 executable: fmt
    ");
    assert!(!launcher.is_symlink());
    assert_eq!(fs_err::read_to_string(&other)?, "shared script");
    context.tool_uninstall().arg("third").assert().success();
    assert!(!other.is_symlink());
    // The remaining receipts only authorized unlinking their own directory entries.
    assert_eq!(fs_err::read_to_string(&copy)?, "shared script");
    Ok(())
}

/// Resolve aliases of the environment even when the entire scripts directory is gone.
#[cfg(unix)]
#[test]
fn tool_uninstall_dangling_launcher() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let (filename, wheel) = WheelBuilder::new(&"app".parse()?, &"1.0".parse()?)
        .files(&[("app-1.0.data/data/bin/nested/fmt", "script")])
        .build();
    context.temp_dir.child(&filename).write_binary(&wheel)?;
    fs_err::create_dir(context.temp_dir.join("work"))?;
    context
        .tool_install()
        .arg("--offline")
        .arg(context.temp_dir.join(filename))
        .env(EnvVars::UV_TOOL_DIR, context.temp_dir.join("work/../tools"))
        .assert()
        .success();
    fs_err::remove_dir_all(context.temp_dir.join("tools/app/bin"))?;
    let alias = context.temp_dir.join("alias");
    fs_err::os::unix::fs::symlink(context.temp_dir.join("tools"), &alias)?;

    uv_snapshot!(context.filters(), context.tool_uninstall()
        .arg("app")
        .env(EnvVars::UV_TOOL_DIR, alias), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 1 executable: fmt
    ");
    assert!(!context.temp_dir.join("bin/fmt").is_symlink());
    Ok(())
}
