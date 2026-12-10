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

/// A replacement of the same size can still be a different script.
#[test]
fn tool_uninstall_preserves_replaced_script() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let (filename, wheel) = WheelBuilder::new(&"original".parse()?, &"1.0".parse()?)
        .files(&[("original-1.0.data/scripts/fmt", "tool script")])
        .build();
    let wheel_path = context.temp_dir.child(filename);
    wheel_path.write_binary(&wheel)?;
    context
        .tool_install()
        .arg(wheel_path.path())
        .assert()
        .success();

    let launcher = context.temp_dir.child("bin/fmt");
    fs_err::remove_file(launcher.path())?;
    launcher.write_str("user script")?;
    uv_snapshot!(context.filters(), context.tool_uninstall().arg("original"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Removed environment for `original`
    ");
    assert!(!context.temp_dir.child("tools/original").exists());
    assert_eq!(context.read("bin/fmt"), "user script");
    Ok(())
}

/// Windows interpreters can also use a POSIX-style virtual environment layout.
#[cfg(windows)]
#[test]
fn tool_uninstall_windows_bin_layout() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let (filename, wheel) = WheelBuilder::new(&"original".parse()?, &"1.0".parse()?)
        .files(&[("original-1.0.data/scripts/fmt.exe", "tool script")])
        .build();
    let wheel_path = context.temp_dir.child(filename);
    wheel_path.write_binary(&wheel)?;
    context
        .tool_install()
        .arg(wheel_path.path())
        .assert()
        .success();
    let tool = context.temp_dir.child("tools/original");
    fs_err::rename(tool.join("Scripts"), tool.join("bin"))?;
    fs_err::remove_file(tool.join("bin/python.exe"))?;
    fs_err::create_dir(tool.join("Scripts"))?;
    uv_snapshot!(context.filters(), context.tool_uninstall().arg("original"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 1 executable: fmt
    ");
    uv_test::assert_path_missing(context.temp_dir.child("bin/fmt.exe"));
    assert!(!tool.exists());
    Ok(())
}

/// Two different receipt spellings can refer to the same Windows launcher.
#[cfg(windows)]
#[test]
fn tool_uninstall_unicode_executable_takeover() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"original".parse()?, &"1.0".parse()?)
        .files(&[("original-1.0.data/scripts/café.exe", "shared script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"replacement".parse()?, &"1.0".parse()?)
        .files(&[("replacement-1.0.data/scripts/CAFÉ.exe", "shared script")])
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
    assert_eq!(context.read("bin/CAFÉ.exe"), "shared script");
    uv_snapshot!(context.filters(), context.tool_uninstall().arg("replacement"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Uninstalled 1 executable: CAFÉ
    ");
    uv_test::assert_path_missing(context.temp_dir.child("bin/CAFÉ.exe"));
    Ok(())
}

/// Removing a locked environment can delete some of its scripts before failing.
#[test]
#[cfg(windows)]
fn tool_uninstall_locked_environment() -> Result<()> {
    use fs_err::os::windows::fs::OpenOptionsExt;

    let context = uv_test::test_context!("3.12").with_tool_dirs();
    context
        .tool_install()
        .args(["--no-index", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .arg("simple-launcher")
        .assert()
        .success();
    let launcher = context.temp_dir.child("bin/simple_launcher.exe");
    assert!(launcher.exists());
    let lock = fs_err::OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .open(context.temp_dir.join("tools/simple-launcher/locked"))?;

    context
        .tool_uninstall()
        .arg("simple-launcher")
        .assert()
        .failure()
        .stderr(predicates::str::contains("locked"));
    uv_test::assert_path_missing(&launcher);
    drop(lock);
    context
        .tool_uninstall()
        .arg("simple-launcher")
        .assert()
        .success();
    assert!(!context.temp_dir.child("tools/simple-launcher").exists());
    Ok(())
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
    uv_test::assert_path_missing(context.temp_dir.child("bin/fmt"));
    Ok(())
}
