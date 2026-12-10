use std::process::Command;

use anyhow::{Result, bail};
use assert_cmd::assert::OutputAssertExt;
use assert_fs::prelude::*;
use indoc::{formatdoc, indoc};
use insta::assert_snapshot;
use predicates::prelude::predicate;
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use uv_static::EnvVars;

use uv_test::package_server::PackageServer;
use uv_test::packse::{PackseServer, WheelBuilder};
use uv_test::{uv_snapshot, venv_bin_path};

#[test]
fn tool_upgrade_empty() {
    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .arg("-p")
        .arg("3.13")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");

    // Install the latest `babel`.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg("https://pypi.org/simple/")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.14.0
    Installed 1 executable: pybabel
    ");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .arg("-p")
        .arg("3.12")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");
}

#[test]
fn tool_upgrade_all_ignores_invalid_tool_name() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");
    let bin_dir = context.temp_dir.child("bin");

    tool_dir.child("tool backup").create_dir_all()?;

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    warning: Ignoring tool directory `tools/tool backup` with an invalid package name; move it outside the tool directory, or remove it if no longer needed
    Nothing to upgrade
    ");

    Ok(())
}

#[test]
fn tool_upgrade_all_unreadable_receipt() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");

    tool_dir.child("babel").create_dir_all()?;
    tool_dir
        .child("babel")
        .child("uv-receipt.toml")
        .write_binary(&[0xff])?;

    uv_snapshot!(context.filters(), context.tool_upgrade().arg("--all"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to inspect installed tools in `tools`
      cause: failed to read from file `[TEMP_DIR]/tools/babel/uv-receipt.toml`: stream did not contain valid UTF-8
    ");

    Ok(())
}

#[test]
fn tool_upgrade_preserves_workspace_member_editability() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    let root_pyproject = context.temp_dir.child("pyproject.toml");
    root_pyproject.write_str(indoc! {
        r#"
        [project]
        name = "root"
        version = "0.1.0"
        requires-python = ">=3.12"
        dependencies = ["child"]

        [project.scripts]
        root_cli = "root:main"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"

        [tool.uv.sources]
        child = { workspace = true }

        [tool.uv.workspace]
        members = ["child"]
        "#
    })?;

    let root_src = context.temp_dir.child("src").child("root");
    root_src.create_dir_all()?;
    root_src.child("__init__.py").write_str(indoc! {
        r"
        def main():
            import child
            print(child.MESSAGE)
        "
    })?;

    let child = context.temp_dir.child("child");
    child.create_dir_all()?;
    child.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "child"
        version = "0.1.0"
        requires-python = ">=3.12"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;

    let child_src = child.child("src").child("child");
    child_src.create_dir_all()?;
    child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'OK'\n")?;

    let status = context
        .tool_install()
        .arg(context.temp_dir.path())
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .status()
        .expect("failed to run uv tool install");
    assert!(status.success());

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    OK
    ");

    child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'PRE-UPGRADE'\n")?;

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    OK
    ");

    let status = context
        .tool_upgrade()
        .arg("root")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .status()
        .expect("failed to run uv tool upgrade");
    assert!(status.success());

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    OK
    ");

    child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'POST-UPGRADE'\n")?;

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    OK
    ");

    Ok(())
}

#[test]
fn tool_upgrade_preserves_mixed_workspace_member_editability() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    let tool_root = context.temp_dir.child("tool-root");
    tool_root.create_dir_all()?;
    tool_root.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "tool-root"
        version = "0.1.0"
        requires-python = ">=3.12"

        [project.scripts]
        root_cli = "tool_root:main"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    let tool_root_src = tool_root.child("src").child("tool_root");
    tool_root_src.create_dir_all()?;
    tool_root_src.child("__init__.py").write_str(indoc! {
        r#"
        def main():
            import importlib.metadata
            import other_child

            print(f"{importlib.metadata.version('tool-root')} {other_child.MESSAGE}")
        "#
    })?;

    let other_workspace = context.temp_dir.child("other-workspace");
    other_workspace.create_dir_all()?;
    other_workspace
        .child("pyproject.toml")
        .write_str(indoc! {r#"
        [project]
        name = "other-workspace"
        version = "0.1.0"
        requires-python = ">=3.12"
        dependencies = ["other-child"]

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"

        [tool.uv.sources]
        other-child = { workspace = true }

        [tool.uv.workspace]
        members = ["packages/*"]
    "#})?;
    let other_workspace_src = other_workspace.child("src").child("other_workspace");
    other_workspace_src.create_dir_all()?;
    other_workspace_src.child("__init__.py").touch()?;

    let other_child = other_workspace.child("packages").child("other-child");
    other_child.create_dir_all()?;
    other_child.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "other-child"
        version = "0.1.0"
        requires-python = ">=3.12"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    let other_child_src = other_child.child("src").child("other_child");
    other_child_src.create_dir_all()?;
    other_child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'OK'\n")?;

    let status = context
        .tool_install()
        .arg("--with-editable")
        .arg(other_workspace.path())
        .arg(tool_root.path())
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .status()
        .expect("failed to run uv tool install");
    assert!(status.success());

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    0.1.0 OK
    ");

    tool_root.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "tool-root"
        version = "0.1.1"
        requires-python = ">=3.12"

        [project.scripts]
        root_cli = "tool_root:main"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;

    let status = context
        .tool_upgrade()
        .arg("tool-root")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .status()
        .expect("failed to run uv tool upgrade");
    assert!(status.success());

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    0.1.1 OK
    ");

    other_child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'POST-UPGRADE'\n")?;

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    0.1.1 POST-UPGRADE
    ");

    Ok(())
}

#[test]
fn tool_upgrade_preserves_mixed_workspace_member_non_editability() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    let tool_root = context.temp_dir.child("tool-root");
    tool_root.create_dir_all()?;
    tool_root.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "tool-root"
        version = "0.1.0"
        requires-python = ">=3.12"

        [project.scripts]
        root_cli = "tool_root:main"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    let tool_root_src = tool_root.child("src").child("tool_root");
    tool_root_src.create_dir_all()?;
    tool_root_src.child("__init__.py").write_str(indoc! {
        r#"
        def main():
            import importlib.metadata
            import other_child

            print(f"{importlib.metadata.version('tool-root')} {other_child.MESSAGE}")
        "#
    })?;

    let other_workspace = context.temp_dir.child("other-workspace");
    other_workspace.create_dir_all()?;
    other_workspace
        .child("pyproject.toml")
        .write_str(indoc! {r#"
        [project]
        name = "other-workspace"
        version = "0.1.0"
        requires-python = ">=3.12"
        dependencies = ["other-child"]

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"

        [tool.uv.sources]
        other-child = { workspace = true }

        [tool.uv.workspace]
        members = ["packages/*"]
    "#})?;
    let other_workspace_src = other_workspace.child("src").child("other_workspace");
    other_workspace_src.create_dir_all()?;
    other_workspace_src.child("__init__.py").touch()?;

    let other_child = other_workspace.child("packages").child("other-child");
    other_child.create_dir_all()?;
    other_child.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "other-child"
        version = "0.1.0"
        requires-python = ">=3.12"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    let other_child_src = other_child.child("src").child("other_child");
    other_child_src.create_dir_all()?;
    other_child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'OK'\n")?;

    let status = context
        .tool_install()
        .arg("--editable")
        .arg("--with")
        .arg(other_workspace.path())
        .arg(tool_root.path())
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .status()
        .expect("failed to run uv tool install");
    assert!(status.success());

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    0.1.0 OK
    ");

    tool_root.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "tool-root"
        version = "0.1.1"
        requires-python = ">=3.12"

        [project.scripts]
        root_cli = "tool_root:main"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;

    let status = context
        .tool_upgrade()
        .arg("tool-root")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .status()
        .expect("failed to run uv tool upgrade");
    assert!(status.success());

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    0.1.1 OK
    ");

    other_child_src
        .child("__init__.py")
        .write_str("MESSAGE = 'POST-UPGRADE'\n")?;

    uv_snapshot!(context.filters(), Command::new("root_cli").env(EnvVars::PATH, bin_dir.as_os_str()), @r"
    exit_code: 0 (success)
    ----- stdout -----
    0.1.1 OK
    ");

    Ok(())
}

#[test]
fn tool_upgrade_name() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel` by installing from the new index, which should upgrade to the latest version.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.14.0
     - babel==2.6.0
     + babel==2.14.0
     - pytz==2018.5
    Installed 1 executable: pybabel
    ");
}

#[test]
fn tool_upgrade_recomputes_relative_exclude_newer() {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    context
        .tool_install()
        .arg("black")
        .arg("--exclude-newer")
        .arg("3 weeks")
        .env_remove(EnvVars::UV_EXCLUDE_NEWER)
        .env(
            EnvVars::UV_INTERNAL__TEST_CURRENT_TIMESTAMP,
            "2024-03-22T00:00:00Z",
        )
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("black")
        .env_remove(EnvVars::UV_EXCLUDE_NEWER)
        .env(EnvVars::UV_INTERNAL__TEST_CURRENT_TIMESTAMP, "2024-04-15T00:00:00Z")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated black v24.2.0 -> v24.3.0
     - black==24.2.0
     + black==24.3.0
     - packaging==23.2
     + packaging==24.0
    Installed 2 executables: black, blackd
    ");

    insta::with_settings!({
        filters => context.filters(),
    }, {
        assert_snapshot!(context.read("tools/black/uv-receipt.toml"), @r#"
        [tool]
        requirements = [{ name = "black" }]
        entrypoints = [
            { name = "black", install-path = "[TEMP_DIR]/bin/black", from = "black" },
            { name = "blackd", install-path = "[TEMP_DIR]/bin/blackd", from = "black" },
        ]

        [tool.options]
        exclude-newer = "2024-03-25T00:00:00Z"
        exclude-newer-span = "P3W"
        "#);
    });
}

/// An explicit settings override must be saved even when no packages need upgrading.
#[test]
fn tool_upgrade_noop_updates_options() {
    let index = old_tool_index();
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    uv_snapshot!(context.filters(), context.tool_install()
        .arg("python-dotenv")
        .arg("--index-url")
        .arg(index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 1 package in [TIME]
    Prepared 1 package in [TIME]
    Installed 1 package in [TIME]
     + python-dotenv==0.10.2.post2
    Installed 1 executable: dotenv
    ");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("python-dotenv")
        .arg("--exclude-newer")
        .arg("false")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");

    insta::with_settings!({ filters => context.filters() }, {
        assert_snapshot!(context.read("tools/python-dotenv/uv-receipt.toml"), @r#"
        [tool]
        requirements = [{ name = "python-dotenv" }]
        entrypoints = [
            { name = "dotenv", install-path = "[TEMP_DIR]/bin/dotenv", from = "python-dotenv" },
        ]

        [tool.options]
        index-url = "http://[LOCALHOST]/simple/"
        exclude-newer = false
        "#);
    });
}

#[test]
fn tool_upgrade_multiple_names() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `python-dotenv` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("python-dotenv")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + python-dotenv==0.10.2.post2
    Installed 1 executable: dotenv
    ");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel` and `python-dotenv` from the new index.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("python-dotenv")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.14.0
     - babel==2.6.0
     + babel==2.14.0
     - pytz==2018.5
    Installed 1 executable: pybabel
    Updated python-dotenv v0.10.2.post2 -> v1.0.1
     - python-dotenv==0.10.2.post2
     + python-dotenv==1.0.1
    Installed 1 executable: dotenv
    ");
}

#[test]
fn tool_upgrade_pinned_hint() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install a specific version of `babel` so the receipt records an exact pin.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel==2.6.0")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Attempt to upgrade `babel`; it should remain pinned and emit a hint explaining why.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Modified babel environment
     - pytz==2018.5
     + pytz==2024.1

    hint: `babel` is pinned to `2.6.0` (installed with an exact version pin); reinstall with `uv tool install babel@latest` to upgrade to a new version.
    ");
}

#[test]
fn tool_upgrade_pinned_hint_with_mixed_constraint() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install a specific version of `babel` with an additional constraint to ensure the requirement
    // contains multiple specifiers while still including an exact pin.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel>=2.0,==2.6.0")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Attempt to upgrade `babel`; it should remain pinned and emit a hint explaining why.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Modified babel environment
     - pytz==2018.5
     + pytz==2024.1

    hint: `babel` is pinned to `2.6.0` (installed with an exact version pin); reinstall with `uv tool install babel@latest` to upgrade to a new version.
    ");
}

#[test]
fn tool_upgrade_all() -> Result<()> {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");
    let bin_dir = context.temp_dir.child("bin");

    // Install `python-dotenv` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("python-dotenv")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + python-dotenv==0.10.2.post2
    Installed 1 executable: dotenv
    ");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // An invalid directory must not prevent valid tools from being upgraded.
    tool_dir.child("tool backup").create_dir_all()?;

    // Upgrade all from the new index.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    warning: Ignoring tool directory `tools/tool backup` with an invalid package name; move it outside the tool directory, or remove it if no longer needed
    Updated babel v2.6.0 -> v2.14.0
     - babel==2.6.0
     + babel==2.14.0
     - pytz==2018.5
    Installed 1 executable: pybabel
    Updated python-dotenv v0.10.2.post2 -> v1.0.1
     - python-dotenv==0.10.2.post2
     + python-dotenv==1.0.1
    Installed 1 executable: dotenv
    ");

    Ok(())
}

/// With `tool-install-locks`, the installed versions are used as resolver preferences, which must
/// not prevent the upgrade from selecting newer versions.
#[test]
fn tool_upgrade_all_tool_install_locks() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Upgrade all from the new index.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.14.0
     - babel==2.6.0
     + babel==2.14.0
     - pytz==2018.5
    Installed 1 executable: pybabel
    ");
}

#[test]
fn tool_upgrade_missing_tools() {
    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Attempt to upgrade `black` and `ruff`.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("black")
        .arg("ruff")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: Failed to upgrade black
      cause: `black` is not installed

    hint: To install `black`, run `uv tool install black`.
    error: Failed to upgrade ruff
      cause: `ruff` is not installed

    hint: To install `ruff`, run `uv tool install ruff`.
    ");

    // Attempt to upgrade all.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");
}

#[test]
fn tool_upgrade_not_stop_if_upgrade_fails() -> anyhow::Result<()> {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");
    let bin_dir = context.temp_dir.child("bin");

    // Install `python-dotenv` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("python-dotenv")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + python-dotenv==0.10.2.post2
    Installed 1 executable: dotenv
    ");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Break the receipt for python-dotenv
    tool_dir
        .child("python-dotenv")
        .child("uv-receipt.toml")
        .write_str("Invalid receipt")?;

    // Upgrade all from the new index.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--all")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.14.0
     - babel==2.6.0
     + babel==2.14.0
     - pytz==2018.5
    Installed 1 executable: pybabel
    error: Failed to upgrade python-dotenv
      cause: `python-dotenv` is missing a valid receipt

    hint: To reinstall `python-dotenv`, run `uv tool install --force python-dotenv`.
    ");

    Ok(())
}

#[test]
fn tool_upgrade_settings() {
    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `black` with `lowest-direct`.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("black>=23")
        .arg("--resolution=lowest-direct")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + black==23.1.0
     + click==8.1.7
     + mypy-extensions==1.0.0
     + packaging==24.0
     + pathspec==0.12.1
     + platformdirs==4.2.0
    Installed 2 executables: black, blackd
    ");

    // Upgrade `black`. This should be a no-op, since the resolution is set to `lowest-direct`.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("black")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");

    // Upgrade `black`, but override the resolution.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("black")
        .arg("--resolution=highest")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated black v23.1.0 -> v24.3.0
     - black==23.1.0
     + black==24.3.0
    Installed 2 executables: black, blackd
    ");
}

#[test]
fn tool_upgrade_no_binary_package_env_var() {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    uv_snapshot!(context.filters(), context.tool_install()
        .arg("black>=23")
        .arg("--resolution=lowest-direct")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 6 packages in [TIME]
    Prepared 6 packages in [TIME]
    Installed 6 packages in [TIME]
     + black==23.1.0
     + click==8.1.7
     + mypy-extensions==1.0.0
     + packaging==24.0
     + pathspec==0.12.1
     + platformdirs==4.2.0
    Installed 2 executables: black, blackd
    ");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("black")
        .arg("--resolution=highest")
        .env(EnvVars::UV_NO_BINARY_PACKAGE, "iniconfig")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated black v23.1.0 -> v24.3.0
     - black==23.1.0
     + black==24.3.0
    Installed 2 executables: black, blackd
    ");

    let receipt: toml::Value =
        toml::from_str(&context.read("tools/black/uv-receipt.toml")).unwrap();
    assert_snapshot!(
        receipt["tool"]["options"]["no-binary-package"].to_string(),
        @r#"["iniconfig"]"#
    );
}

#[test]
fn tool_upgrade_respect_constraints() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel<2.10")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel` from the new index. It should be updated, but not beyond the constraint.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.9.1
     - babel==2.6.0
     + babel==2.9.1
     - pytz==2018.5
     + pytz==2024.1
    Installed 1 executable: pybabel
    ");
}

#[test]
fn tool_upgrade_constraint() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `babel` from the old index.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel`, but apply a constraint inline.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel<2.12.0")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.11.0
     - babel==2.6.0
     + babel==2.11.0
     - pytz==2018.5
     + pytz==2024.1
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel`, but apply a constraint via `--upgrade-package`.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .arg("--upgrade-package")
        .arg("babel<2.14.0")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    warning: `--upgrade-package` is enabled by default on `uv tool upgrade`
    Updated babel v2.11.0 -> v2.13.1
     - babel==2.11.0
     + babel==2.13.1
     - pytz==2024.1
     + setuptools==69.2.0
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel` without a constraint.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.13.1 -> v2.14.0
     - babel==2.13.1
     + babel==2.14.0
     - setuptools==69.2.0
    Installed 1 executable: pybabel
    ");

    // Passing `--upgrade` explicitly should warn.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .arg("--upgrade")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    warning: `--upgrade` is enabled by default on `uv tool upgrade`
    Nothing to upgrade
    ");
}

/// Upgrade an explicitly installed `--with` dependency while the tool remains pinned.
#[test]
fn tool_upgrade_with() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // `python-dotenv` has no dependencies; `pytz` is added solely through `--with`.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("python-dotenv==0.10.2.post2")
        .arg("--with")
        .arg("pytz")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + python-dotenv==0.10.2.post2
     + pytz==2018.5
    Installed 1 executable: dotenv
    ");

    // The receipt should retain `pytz` and allow it to upgrade independently of the tool.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("python-dotenv")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Modified python-dotenv environment
     - pytz==2018.5
     + pytz==2024.1

    hint: `python-dotenv` is pinned to `0.10.2.post2` (installed with an exact version pin); reinstall with `uv tool install python-dotenv@latest` to upgrade to a new version.
    ");
}

#[test]
fn tool_upgrade_python() {
    let old_index = old_tool_index();

    let context = uv_test::test_context_with_versions!(&["3.11", "3.12"])
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    uv_snapshot!(context.filters(), context.tool_install()
    .arg("babel==2.6.0")
    .arg("--index-url")
    .arg(old_index.index_url())
    .arg("--python").arg("3.11")
    .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    uv_snapshot!(
        context.filters(),
        context.tool_upgrade().arg("babel")
        .arg("--python").arg("3.12")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    Upgraded tool environment for `babel` to Python 3.12
    "
    );

    insta::with_settings!({
        filters => context.filters(),
    }, {
        let content = context.read("tools/babel/pyvenv.cfg");
        let lines: Vec<&str> = content.split('\n').collect();
        assert_snapshot!(lines[lines.len() - 3], @"version_info = 3.12.[X]");
    });
}

#[test]
fn tool_upgrade_python_with_all() {
    let old_index = old_tool_index();

    let context = uv_test::test_context_with_versions!(&["3.11", "3.12"])
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    uv_snapshot!(context.filters(), context.tool_install()
    .arg("babel==2.6.0")
    .arg("--index-url")
    .arg(old_index.index_url())
    .arg("--python").arg("3.11")
    .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    ");

    uv_snapshot!(context.filters(), context.tool_install()
    .arg("python-dotenv")
    .arg("--index-url")
    .arg(old_index.index_url())
    .arg("--python").arg("3.11")
    .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + python-dotenv==0.10.2.post2
    Installed 1 executable: dotenv
    ");

    uv_snapshot!(
        context.filters(),
        context.tool_upgrade().arg("--all")
        .arg("--python").arg("3.12")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
     + pytz==2018.5
    Installed 1 executable: pybabel
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + python-dotenv==0.10.2.post2
    Installed 1 executable: dotenv
    Upgraded tool environments for `babel` and `python-dotenv` to Python 3.12
    "
    );

    insta::with_settings!({
        filters => context.filters(),
    }, {
        let content = context.read("tools/babel/pyvenv.cfg");
        let lines: Vec<&str> = content.split('\n').collect();
        assert_snapshot!(lines[lines.len() - 3], @"version_info = 3.12.[X]");
    });

    insta::with_settings!({
        filters => context.filters(),
    }, {
        let content = context.read("tools/python-dotenv/pyvenv.cfg");
        let lines: Vec<&str> = content.split('\n').collect();
        assert_snapshot!(lines[lines.len() - 3], @"version_info = 3.12.[X]");
    });
}

/// Upgrade a tool together with any additional entrypoints from other
/// packages.
#[test]
fn test_tool_upgrade_additional_entrypoints() {
    let context = uv_test::test_context_with_versions!(&["3.11", "3.12"])
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    // Install `babel` entrypoint, and all additional ones from `black` too.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("--python")
        .arg("3.11")
        .arg("--with-executables-from")
        .arg("black")
        .arg("babel==2.14.0")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.14.0
     + black==24.3.0
     + click==8.1.7
     + mypy-extensions==1.0.0
     + packaging==24.0
     + pathspec==0.12.1
     + platformdirs==4.2.0
    Installed 2 executables from `black`: black, blackd
    Installed 1 executable: pybabel
    ");

    // Upgrade python, and make sure that all the entrypoints above get
    // re-installed.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("--python")
        .arg("3.12")
        .arg("babel")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.14.0
     + black==24.3.0
     + click==8.1.7
     + mypy-extensions==1.0.0
     + packaging==24.0
     + pathspec==0.12.1
     + platformdirs==4.2.0
    Installed 2 executables from `black`: black, blackd
    Installed 1 executable: pybabel
    Upgraded tool environment for `babel` to Python 3.12
    ");
}

/// Upgrade a tool with an excluded dependency.
///
/// Compare with `tool_upgrade_respect_constraints`, which shows `pytz` being
/// upgraded alongside `babel`. Here, `pytz` is excluded, so it should remain
/// absent after the upgrade.
#[test]
fn tool_upgrade_excludes() {
    let old_index = old_tool_index();
    let new_index = new_tool_index();

    let context = uv_test::test_context!("3.12")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");

    let excludes_txt = context.temp_dir.child("excludes.txt");
    excludes_txt.write_str("pytz").unwrap();

    // Install `babel` from the old index.
    // `pytz` is excluded, so it won't be installed despite being a dependency.
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("babel<2.10")
        .arg("--excludes")
        .arg("excludes.txt")
        .arg("--index-url")
        .arg(old_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + babel==2.6.0
    Installed 1 executable: pybabel
    ");

    // Upgrade `babel` from the new index. Babel should be updated (within the `<2.10`
    // constraint), but `pytz` should remain excluded.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("babel")
        .arg("--index-url")
        .arg(new_index.index_url())
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated babel v2.6.0 -> v2.9.1
     - babel==2.6.0
     + babel==2.9.1
    Installed 1 executable: pybabel
    ");
}

/// Reuse the configured index username when the tool receipt has stripped its credentials.
///
/// See: <https://github.com/astral-sh/uv/issues/21216>
#[tokio::test]
async fn tool_upgrade_index_url_keyring_auth() -> Result<()> {
    let keyring_context = uv_test::test_context!("3.12");
    keyring_context
        .pip_install()
        .arg(
            keyring_context
                .workspace_root
                .join("test")
                .join("packages")
                .join("keyring_test_plugin"),
        )
        .assert()
        .success();

    let proxy = crate::pypi_proxy::start().await;
    let context = uv_test::test_context!("3.12")
        .with_exclude_newer("2025-01-18T00:00:00Z")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");
    let path = std::env::join_paths([venv_bin_path(&keyring_context.venv), bin_dir.to_path_buf()])?;
    let credentials = format!(
        r#"{{"{host}": {{"public": "heron"}}}}"#,
        host = proxy.host_port()
    );

    let uv_toml = context.temp_dir.child("uv.toml");
    uv_toml.write_str(&format!(
        indoc! {r#"
            index-url = "{}"
            keyring-provider = "subprocess"
        "#},
        proxy.username_url("public", "/basic-auth/simple/")
    ))?;

    context
        .tool_install()
        .arg("executable-application")
        .arg("--index-url")
        .arg(proxy.username_url("public", "/basic-auth/simple"))
        .arg("--config-file")
        .arg(uv_toml.as_os_str())
        .env_remove(EnvVars::UV_DEFAULT_INDEX)
        .env(EnvVars::KEYRING_TEST_CREDENTIALS, &credentials)
        .env(EnvVars::PATH, &path)
        .assert()
        .success();

    let receipt = context.read("tools/executable-application/uv-receipt.toml");
    insta::with_settings!({
        filters => context.filters(),
    }, {
        assert_snapshot!(receipt, @r#"
        [tool]
        requirements = [{ name = "executable-application" }]
        entrypoints = [
            { name = "app", install-path = "[TEMP_DIR]/bin/app", from = "executable-application" },
        ]

        [tool.options]
        index-url = "http://[LOCALHOST]/basic-auth/simple"
        keyring-provider = "subprocess"
        exclude-newer = "2025-01-18T00:00:00Z"
        "#);
    });

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("executable-application")
        .arg("--config-file")
        .arg(uv_toml.as_os_str())
        .env_remove(EnvVars::UV_DEFAULT_INDEX)
        .env(EnvVars::KEYRING_TEST_CREDENTIALS, &credentials)
        .env(EnvVars::PATH, &path), @"
    exit_code: 0 (success)
    ----- stderr -----
    Keyring request for public@http://[LOCALHOST]/basic-auth/simple/
    Keyring request for public@[LOCALHOST]
    Nothing to upgrade
    ");

    Ok(())
}

/// When upgrading a tool from an authenticated index with invalid credentials,
/// the command should fail with an auth error rather than silently reporting
/// "Nothing to upgrade".
///
/// See: <https://github.com/astral-sh/uv/issues/18120>
#[tokio::test]
async fn tool_upgrade_invalid_auth() -> Result<()> {
    let proxy = crate::pypi_proxy::start().await;
    let context = uv_test::test_context!("3.12")
        .with_exclude_newer("2025-01-18T00:00:00Z")
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs()
        .with_filtered_http_retries();
    let bin_dir = context.temp_dir.child("bin");

    // Install `executable-application` from an authenticated index using `--index`.
    // The receipt will store `authenticate = "auto"` (not "always").
    uv_snapshot!(context.filters(), context.tool_install()
        .arg("executable-application")
        .arg("--index")
        .arg(proxy.authenticated_url("public", "heron", "/basic-auth/simple"))
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved [N] packages in [TIME]
    Prepared [N] packages in [TIME]
    Installed [N] packages in [TIME]
     + executable-application==0.3.0
    Installed 1 executable: app
    ");

    insta::with_settings!({
        filters => context.filters(),
    }, {
        // Verify the receipt has `authenticate = "always"` (promoted from "auto" because the
        // original URL had embedded credentials).
        assert_snapshot!(context.read("tools/executable-application/uv-receipt.toml"), @r#"
        [tool]
        requirements = [{ name = "executable-application" }]
        entrypoints = [
            { name = "app", install-path = "[TEMP_DIR]/bin/app", from = "executable-application" },
        ]

        [tool.options]
        index = [{ url = "http://[LOCALHOST]/basic-auth/simple", explicit = false, default = false, format = "simple", authenticate = "always" }]
        exclude-newer = "2025-01-18T00:00:00Z"
        "#);
    });

    // Attempt to upgrade without providing credentials.
    // Because the receipt now stores `authenticate = "always"`, the upgrade should fail
    // with a credentials error rather than silently reporting "Nothing to upgrade".
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("executable-application")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade executable-application
      cause: Failed to fetch: http://[LOCALHOST]/basic-auth/simple/executable-application/
      cause: Missing credentials for: http://[LOCALHOST]/basic-auth/simple/executable-application/
    ");

    Ok(())
}

#[test]
fn tool_upgrade_writes_preview_lock() {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let tool_dir = context.temp_dir.child("tools");
    let bin_dir = context.temp_dir.child("bin");

    context
        .tool_install()
        .arg("simple-launcher")
        .arg("--no-index")
        .arg("--find-links")
        .arg(context.workspace_root.join("test/links"))
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    let lock_path = tool_dir.child("simple-launcher").child("uv.lock");
    lock_path.assert(predicate::path::missing());
    context
        .tool_upgrade()
        .arg("simple-launcher")
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    insta::with_settings!({ filters => context.filters() }, {
        assert_snapshot!(context.read("tools/simple-launcher/uv.lock"), @r#"
        version = 1
        revision = 5
        requires-python = ">=3.12"

        [options]
        exclude-newer = "2024-03-25T00:00:00Z"

        [manifest]
        requirements = [{ name = "simple-launcher" }]
        constraints = [{ name = "simple-launcher" }]

        [[package]]
        name = "simple-launcher"
        version = "0.1.0"
        source = { registry = "[WORKSPACE]/test/links" }
        wheels = [
            { path = "[WORKSPACE]/test/links/simple_launcher-0.1.0-py3-none-any.whl" },
        ]
        "#);
    });
}

/// Mount a minimal package index for `simple-launcher` with a caller-provided wheel hash.
///
/// Serving the metadata separately lets the resolver record the advertised hash without
/// downloading the wheel that the installer will later verify.
async fn mount_simple_launcher_index(server: &PackageServer, hash: &str, wheel: &[u8]) {
    let wheel_filename = "simple_launcher-0.1.0-py3-none-any.whl";
    server
        .serve_with(
            wheel_filename,
            wheel,
            Some(hash),
            json!({ "core-metadata": true }),
        )
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/{wheel_filename}.metadata")))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {"
            Metadata-Version: 2.1
            Name: simple-launcher
            Version: 0.1.0
            Requires-Python: >=3.8
        "}))
        .mount(server.mock_server())
        .await;
}

/// When the default is a proxy, both receipt fields should identify the upstream.
#[tokio::test]
async fn tool_upgrade_migrated_proxy_default() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");
    let wheel = context.read_bytes(
        context
            .workspace_root
            .join("test/links/simple_launcher-0.1.0-py3-none-any.whl"),
    );
    let server = PackageServer::new(&"simple-launcher".parse()?).await;
    mount_simple_launcher_index(
        &server,
        "5327e0bb67cdb46800999de6dcf034bf0a5335702883494af0d8b7f6ca48cee4",
        &wheel,
    )
    .await;
    let proxy = format!("http://{}/simple/", server.mock_server().address());
    let uv_toml = context.temp_dir.child("uv.toml");
    uv_toml.write_str(&format!("index-url = \"{proxy}\"\n"))?;
    context
        .tool_install()
        .arg("simple-launcher")
        .arg("--config-file")
        .arg(uv_toml.as_os_str())
        .env(EnvVars::UV_PREVIEW_FEATURES, "proxy-index")
        .env(EnvVars::UV_DEFAULT_INDEX, &proxy)
        .env(EnvVars::UV_DEFAULT_INDEX_IS_PROXY, "1")
        .env(EnvVars::UV_PROXY_INDEX, format!("mirror={proxy}"))
        .env(
            EnvVars::proxy_index_proxy_for("MIRROR"),
            "https://pypi.org/simple/",
        )
        .env(
            EnvVars::proxy_index_artifact_base_url("MIRROR"),
            server.file_url(""),
        )
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    insta::with_settings!({ filters => context.filters() }, {
        assert_snapshot!(context.read("tools/simple-launcher/uv-receipt.toml"), @r#"
        [tool]
        requirements = [{ name = "simple-launcher" }]
        entrypoints = [
            { name = "simple_launcher", install-path = "[TEMP_DIR]/bin/simple_launcher", from = "simple-launcher" },
        ]

        [tool.options]
        index = [{ url = "https://pypi.org/simple", explicit = false, default = true, format = "simple", authenticate = "auto" }]
        index-url = "https://pypi.org/simple"
        exclude-newer = "2024-03-25T00:00:00Z"
        "#);
    });

    // Select the same upstream by name on upgrade.
    uv_toml.write_str(indoc! {r#"
        [[index]]
        name = "pypi"
        url = "https://pypi.org/simple"
        default = true
    "#})?;
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("simple-launcher")
        .arg("--no-cache")
        .arg("--config-file").arg(uv_toml.as_os_str())
        .env(EnvVars::UV_PREVIEW_FEATURES, "proxy-index")
        .env(EnvVars::UV_DEFAULT_INDEX, &proxy)
        .env(EnvVars::UV_DEFAULT_INDEX_IS_PROXY, "1")
        .env(EnvVars::UV_PROXY_INDEX, format!("mirror={proxy}"))
        .env(EnvVars::proxy_index_proxy_for("MIRROR"), "pypi")
        .env(EnvVars::proxy_index_artifact_base_url("MIRROR"), server.file_url(""))
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");
    Ok(())
}

/// Even a no-op upgrade should drop an old proxy from the receipt without contacting it.
#[tokio::test]
async fn tool_upgrade_ignores_saved_proxy() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");
    let upstream = old_tool_index();

    context
        .tool_install()
        .arg("python-dotenv")
        .arg("--no-config")
        .arg("--default-index")
        .arg(format!("private={}", upstream.index_url()))
        .env(
            EnvVars::index_artifact_base_url("PRIVATE"),
            upstream.file_url(""),
        )
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    let proxy = MockServer::start().await;
    let receipt_file = context
        .temp_dir
        .child("tools/python-dotenv/uv-receipt.toml");
    let receipt = context.read(&receipt_file);
    receipt_file.write_str(&formatdoc! {r#"
        {receipt}
        [[tool.options.proxy-index]]
        name = "mirror"
        url = "{url}/simple/"
        artifact-base-url = "{url}/files/"
        proxy-for = "private"
        "#,
        url = proxy.uri(),
    })?;

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("python-dotenv")
        .arg("--no-config")
        .arg("--no-cache")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Nothing to upgrade
    ");

    assert!(
        proxy
            .received_requests()
            .await
            .is_some_and(|requests| requests.is_empty())
    );
    assert_eq!(context.read(&receipt_file), receipt);
    Ok(())
}

/// Only the newly configured proxy has the newer release. It requires credentials on upgrade.
#[tokio::test]
async fn tool_upgrade_uses_configured_proxy_without_saving_it() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");
    let old_proxy = old_tool_index();
    let new_proxy = new_tool_index();
    let fallback = MockServer::start().await;

    context
        .tool_install()
        .arg("python-dotenv")
        .arg("--no-config")
        .arg("--index")
        .arg("private=https://private.example.com/simple/")
        .arg("--default-index")
        .arg(format!("fallback={}/simple/", fallback.uri()))
        .env(
            EnvVars::index_artifact_base_url("PRIVATE"),
            "https://private.example.com/files/",
        )
        .env(
            EnvVars::index_artifact_base_url("FALLBACK"),
            "https://fallback.example.com/files/",
        )
        .env(EnvVars::UV_PREVIEW_FEATURES, "proxy-index")
        .env(
            EnvVars::UV_PROXY_INDEX,
            format!("mirror={}", old_proxy.index_url()),
        )
        .env(EnvVars::proxy_index_proxy_for("MIRROR"), "private")
        .env(
            EnvVars::proxy_index_artifact_base_url("MIRROR"),
            old_proxy.file_url(""),
        )
        .env(EnvVars::index_username("MIRROR"), "user")
        .env(EnvVars::index_password("MIRROR"), "secret")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    let receipt_path = "tools/python-dotenv/uv-receipt.toml";
    insta::with_settings!({ filters => context.filters() }, {
        assert_snapshot!(context.read(receipt_path), @r#"
        [tool]
        requirements = [{ name = "python-dotenv" }]
        entrypoints = [
            { name = "dotenv", install-path = "[TEMP_DIR]/bin/dotenv", from = "python-dotenv" },
        ]

        [tool.options]
        index = [{ name = "fallback", url = "http://[LOCALHOST]/simple/", artifact-base-url = "https://fallback.example.com/files/", explicit = false, default = true, format = "simple", authenticate = "auto" }, { name = "private", url = "https://private.example.com/simple/", artifact-base-url = "https://private.example.com/files/", explicit = false, default = false, format = "simple", authenticate = "auto" }]
        exclude-newer = "2024-03-25T00:00:00Z"
        "#);
    });

    let uv_toml = context.temp_dir.child("uv.toml");
    uv_toml.write_str(&formatdoc! {r#"
        preview-features = ["proxy-index"]

        [[proxy-index]]
        name = "mirror"
        url = "{proxy_url}"
        artifact-base-url = "{artifact_url}"
        proxy-for = "https://private.example.com/simple"
        authenticate = "always"
        "#,
        proxy_url = new_proxy.index_url(),
        artifact_url = new_proxy.file_url(""),
    })?;

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("python-dotenv")
        .arg("--config-file")
        .arg(uv_toml.as_os_str())
        .arg("--no-cache")
        .env_remove(EnvVars::index_username("MIRROR"))
        .env_remove(EnvVars::index_password("MIRROR"))
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade python-dotenv
      cause: Failed to fetch: http://[LOCALHOST]/simple/python-dotenv/
      cause: Missing credentials for: http://[LOCALHOST]/simple/python-dotenv/
    ");
    assert!(
        fallback
            .received_requests()
            .await
            .is_some_and(|requests| requests.is_empty())
    );

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("python-dotenv")
        .arg("--config-file")
        .arg(uv_toml.as_os_str())
        .arg("--no-cache")
        .env(EnvVars::index_username("MIRROR"), "user")
        .env(EnvVars::index_password("MIRROR"), "secret")
        .env(EnvVars::index_artifact_base_url("PRIVATE"), "https://private.example.com/packages/")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated python-dotenv v0.10.2.post2 -> v1.0.1
     - python-dotenv==0.10.2.post2
     + python-dotenv==1.0.1
    Installed 1 executable: dotenv
    ");

    insta::with_settings!({ filters => context.filters() }, {
        assert_snapshot!(context.read(receipt_path), @r#"
        [tool]
        requirements = [{ name = "python-dotenv" }]
        entrypoints = [
            { name = "dotenv", install-path = "[TEMP_DIR]/bin/dotenv", from = "python-dotenv" },
        ]

        [tool.options]
        index = [{ name = "fallback", url = "http://[LOCALHOST]/simple/", artifact-base-url = "https://fallback.example.com/files/", explicit = false, default = true, format = "simple", authenticate = "auto" }, { name = "private", url = "https://private.example.com/simple/", artifact-base-url = "https://private.example.com/packages/", explicit = false, default = false, format = "simple", authenticate = "auto" }]
        exclude-newer = "2024-03-25T00:00:00Z"
        "#);
    });
    Ok(())
}

#[tokio::test]
async fn tool_upgrade_mixed_failures() {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let server = MockServer::start().await;
    let index = format!("{}/simple", server.uri());
    context
        .tool_install()
        .arg("simple-launcher")
        .arg("--find-links")
        .arg(context.workspace_root.join("test/links"))
        .arg("--index-url")
        .arg(&index)
        .assert()
        .success();

    Mock::given(method("GET"))
        .and(path("/simple/simple-launcher/"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("simple-launcher")
        .env(EnvVars::UV_HTTP_RETRIES, "0"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade simple-launcher
      cause: Failed to fetch: http://[LOCALHOST]/simple/simple-launcher/
      cause: HTTP status server error (503 Service Unavailable) for url (http://[LOCALHOST]/simple/simple-launcher/)
    ");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("simple-launcher")
        .arg("uninstalled")
        .env(EnvVars::UV_HTTP_RETRIES, "0"), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: Failed to upgrade simple-launcher
      cause: Failed to fetch: http://[LOCALHOST]/simple/simple-launcher/
      cause: HTTP status server error (503 Service Unavailable) for url (http://[LOCALHOST]/simple/simple-launcher/)
    error: Failed to upgrade uninstalled
      cause: `uninstalled` is not installed

    hint: To install `uninstalled`, run `uv tool install uninstalled`.
    ");
}

#[tokio::test]
async fn tool_upgrade_resolution_hints() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");
    let wheel = context.read_bytes(
        context
            .workspace_root
            .join("test/links/simple_launcher-0.1.0-py3-none-any.whl"),
    );
    let server = PackageServer::new(&"simple-launcher".parse()?).await;
    mount_simple_launcher_index(
        &server,
        "5327e0bb67cdb46800999de6dcf034bf0a5335702883494af0d8b7f6ca48cee4",
        &wheel,
    )
    .await;
    let index_url = server.index_url();
    context
        .tool_install()
        .arg("simple-launcher")
        .arg("--index-url")
        .arg(&index_url)
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    server.mock_server().reset().await;
    Mock::given(method("GET"))
        .and(path("/simple/simple-launcher/"))
        .respond_with(ResponseTemplate::new(401))
        .mount(server.mock_server())
        .await;

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("simple-launcher>0.1.0")
        .arg("--index-url")
        .arg(&index_url)
        .arg("--no-cache")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: Failed to upgrade simple-launcher
      cause: No solution found when resolving dependencies
      cause: Because simple-launcher was not found in the package registry and you require simple-launcher>0.1.0, we can conclude that your requirements are unsatisfiable.

    hint: An index URL (http://[LOCALHOST]/simple) could not be queried due to a lack of valid authentication credentials (401 Unauthorized)
    ");

    Ok(())
}

/// Ensure that `tool upgrade` verifies distributions against its newly generated tool lock.
///
/// The initial install and upgrade use the same index URL so that the installed distribution's
/// source preference remains valid, while the index changes the advertised hash before upgrade.
#[tokio::test]
async fn tool_upgrade_lock_verifies_hashes() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_tool_dirs()
        .with_filtered_http_retries();
    let bin_dir = context.temp_dir.child("bin");
    let wheel_filename = "simple_launcher-0.1.0-py3-none-any.whl";
    let wheel = context.read_bytes(
        context
            .workspace_root
            .join("test/links")
            .join(wheel_filename),
    );
    let server = PackageServer::new(&"simple-launcher".parse()?).await;
    mount_simple_launcher_index(
        &server,
        "5327e0bb67cdb46800999de6dcf034bf0a5335702883494af0d8b7f6ca48cee4",
        &wheel,
    )
    .await;
    let index_url = server.index_url();

    context
        .tool_install()
        .arg("simple-launcher")
        .arg("--index-url")
        .arg(&index_url)
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    mount_simple_launcher_index(
        &server,
        "0000000000000000000000000000000000000000000000000000000000000000",
        &wheel,
    )
    .await;

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("simple-launcher")
        .arg("--index-url")
        .arg(&index_url)
        .arg("--reinstall")
        .arg("--no-cache")
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin_dir.as_os_str()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: Failed to upgrade simple-launcher
      cause: Failed to download `simple-launcher==0.1.0`
      cause: Hash mismatch for `simple-launcher==0.1.0`

             Expected:
               sha256:0000000000000000000000000000000000000000000000000000000000000000

             Computed:
               sha256:5327e0bb67cdb46800999de6dcf034bf0a5335702883494af0d8b7f6ca48cee4
    ");

    Ok(())
}

/// Ensure that a lock-backed upgrade recreates the environment for a requested Python version.
#[test]
fn tool_upgrade_lock_uses_requested_python() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&["3.11", "3.12"])
        .with_filtered_counts()
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin_dir = context.temp_dir.child("bin");
    let local_package = context.temp_dir.child("simple-launcher");
    local_package.create_dir_all()?;
    local_package.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "simple-launcher"
        version = "1.0.0"
        requires-python = ">=3.11"

        [project.scripts]
        simple-launcher = "simple_launcher:main"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    let local_package_src = local_package.child("src").child("simple_launcher");
    local_package_src.create_dir_all()?;
    local_package_src
        .child("__init__.py")
        .write_str("def main(): pass\n")?;

    context
        .tool_install()
        .arg(local_package.path())
        .arg("--python")
        .arg("3.11")
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    context
        .tool_upgrade()
        .arg("simple-launcher")
        .arg("--python")
        .arg("3.12")
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin_dir.as_os_str())
        .assert()
        .success();

    let pyvenv = context.read("tools/simple-launcher/pyvenv.cfg");
    let Some(version_info) = pyvenv
        .lines()
        .find(|line| line.starts_with("version_info = "))
    else {
        bail!("Missing `version_info` in tool environment")
    };
    insta::with_settings!({ filters => context.filters() }, {
        assert_snapshot!(version_info, @"version_info = 3.12.[X]");
    });

    Ok(())
}

/// An index containing earlier synthetic tool releases and their dependencies.
fn old_tool_index() -> PackseServer {
    PackseServer::from_inline_toml(indoc! {r#"
        [packages.babel.versions."2.6.0"]
        requires_python = ">=3.11"
        sdist = false
        requires = ["pytz"]
        entry_points = ["pybabel"]

        [packages.pytz.versions."2018.5"]
        requires_python = ">=3.11"
        sdist = false

        [packages.python-dotenv.versions."0.10.2.post2"]
        requires_python = ">=3.11"
        sdist = false
        entry_points = ["dotenv"]
    "#})
    .expect("old tool scenario should parse")
}

/// Later synthetic releases change dependencies to exercise upgrade and removal behavior.
fn new_tool_index() -> PackseServer {
    PackseServer::from_inline_toml(indoc! {r#"
        [packages.babel.versions."2.6.0"]
        requires_python = ">=3.11"
        sdist = false
        requires = ["pytz"]
        entry_points = ["pybabel"]

        [packages.babel.versions."2.9.1"]
        requires_python = ">=3.11"
        sdist = false
        requires = ["pytz"]
        entry_points = ["pybabel"]

        [packages.babel.versions."2.11.0"]
        requires_python = ">=3.11"
        sdist = false
        requires = ["pytz"]
        entry_points = ["pybabel"]

        [packages.babel.versions."2.13.1"]
        requires_python = ">=3.11"
        sdist = false
        requires = ["setuptools"]
        entry_points = ["pybabel"]

        [packages.babel.versions."2.14.0"]
        requires_python = ">=3.11"
        sdist = false
        entry_points = ["pybabel"]

        [packages.pytz.versions."2024.1"]
        requires_python = ">=3.11"
        sdist = false

        [packages.setuptools.versions."69.2.0"]
        requires_python = ">=3.11"
        sdist = false

        [packages.python-dotenv.versions."0.10.2.post2"]
        requires_python = ">=3.11"
        sdist = false
        entry_points = ["dotenv"]

        [packages.python-dotenv.versions."1.0.1"]
        requires_python = ">=3.11"
        sdist = false
        entry_points = ["dotenv"]
    "#})
    .expect("new tool scenario should parse")
}

/// Two distinct symlinks to the same script do not belong to the same tool.
#[cfg(unix)]
#[test]
fn tool_upgrade_case_only_rename() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let bin = context.temp_dir.child("bin");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .entry_points(&["fmt".to_string()])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "formatter"])
        .assert()
        .success();
    let receipt = context.read("tools/formatter/uv-receipt.toml");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .entry_points(&["FMT".to_string()])
        .build();
    wheels.child(filename).write_binary(&wheel)?;

    let lower = bin.child("fmt");
    let upper = bin.child("FMT");
    if upper.exists() {
        // Both spellings name the same entry on a case-insensitive filesystem.
        context.tool_upgrade().arg("formatter").assert().success();
    } else {
        let target = fs_err::read_link(&lower)?;
        fs_err::os::unix::fs::symlink(&target, &upper)?;
        uv_snapshot!(context.filters(), context.tool_upgrade().arg("formatter"), @"
        exit_code: 2 (failure)
        ----- stderr -----
        error: Failed to upgrade formatter
          cause: Executable already exists: FMT (use `uv tool install --force` to overwrite)
        ");
        assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);
        assert_eq!(fs_err::read_link(&upper)?, target);
        Command::new(lower.path()).assert().success();
    }
    Command::new(upper.path()).assert().success();
    Ok(())
}

/// An upgrade can change the case of a Unicode command name even when both
/// spellings resolve to one directory entry.
#[test]
fn tool_upgrade_unicode_rename() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .files(&[("formatter-1.0.data/scripts/café", "old")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "formatter"])
        .assert()
        .success();
    let bin = context.temp_dir.child("bin");
    let aliased = bin.child("CAFÉ").exists();

    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .files(&[("formatter-2.0.data/scripts/CAFÉ", "new")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    uv_snapshot!(context.filters(), context.tool_upgrade().arg("formatter")
        .env(EnvVars::PATH, bin.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated formatter v1.0 -> v2.0
     - formatter==1.0
     + formatter==2.0
    Installed 1 executable: CAFÉ
    ");
    bin.child("CAFÉ").assert("new");
    if !aliased {
        uv_test::assert_path_missing(bin.child("café"));
    }
    Ok(())
}

/// Commands from the same package can share a destination on a case-insensitive filesystem.
#[test]
fn tool_upgrade_aliased_executables() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .files(&[("formatter-1.0.data/scripts/old", "old")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "formatter"])
        .assert()
        .success();

    let scripts = if cfg!(windows) { "Scripts" } else { "bin" };
    let alias = format!("formatter-2.0.data/data/{scripts}/alias/FMT");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .files(&[("formatter-2.0.data/scripts/fmt", "new"), (&alias, "new")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let bin = context.temp_dir.child("bin");
    uv_snapshot!(context.filters(), context.tool_upgrade().arg("formatter")
        .env(EnvVars::PATH, bin.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated formatter v1.0 -> v2.0
     - formatter==1.0
     + formatter==2.0
    Installed 2 executables: FMT, fmt
    ");
    bin.child("fmt").assert("new");
    bin.child("FMT").assert("new");
    uv_test::assert_path_missing(bin.child("old"));
    Ok(())
}

/// An upgrade cannot assign a command to two packages in the same receipt.
#[test]
fn tool_upgrade_duplicate_executable() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .files(&[("formatter-1.0.data/scripts/fmt", "formatter")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/extra", "extra")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args([
            "--no-index",
            "--find-links",
            "wheels",
            "--with-executables-from",
            "extra",
            "formatter",
        ])
        .assert()
        .success();
    let receipt = context.read("tools/formatter/uv-receipt.toml");

    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"2.0".parse()?)
        .files(&[("extra-2.0.data/scripts/fmt", "extra")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    uv_snapshot!(context.filters(), context.tool_upgrade().arg("formatter"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade formatter
      cause: Executable `fmt` is provided by both `extra` and `formatter`
    ");
    assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);
    context.temp_dir.child("bin/fmt").assert("formatter");
    context.temp_dir.child("bin/extra").assert("extra");
    Ok(())
}

/// Suggest the new provider of the command without removing the old one.
#[test]
fn tool_upgrade_executable_moved_to_dependency() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .entry_points(&["formatter".to_string()])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "formatter"])
        .assert()
        .success();
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .requires(&["formatter-cli".parse()?])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"formatter-cli".parse()?, &"1.0".parse()?)
        .entry_points(&["formatter".to_string()])
        .build();
    wheels.child(filename).write_binary(&wheel)?;

    uv_snapshot!(context.filters(), context.tool_upgrade().arg("formatter"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade formatter
      cause: No executables are provided by package `formatter`

    hint: An executable with the name `formatter` is available via dependency `formatter-cli`.
          Did you mean `uv tool install formatter-cli`?
    ");
    let command = context
        .temp_dir
        .child(format!("bin/formatter{}", std::env::consts::EXE_SUFFIX));
    uv_snapshot!(context.filters(), Command::new(command.path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    Hello from formatter!
    ");
    Ok(())
}

/// If a release renames its command, checking for conflicts after installation would
/// leave the old launcher pointing to a script that no longer exists.
#[test]
fn tool_upgrade_executable_conflict() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let bin = context.temp_dir.child("bin");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .files(&[
            ("formatter/old.py", "def main(): print('v1')\n"),
            (
                "formatter-1.0.dist-info/entry_points.txt",
                "[console_scripts]\nformatter = formatter.old:main\n",
            ),
        ])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "formatter"])
        .assert()
        .success();
    let receipt = context.read("tools/formatter/uv-receipt.toml");

    let fmt = bin.child(format!("fmt{}", std::env::consts::EXE_SUFFIX));
    fmt.write_str("my formatter")?;
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .files(&[
            ("formatter/new.py", "def main(): print('v2')\n"),
            (
                "formatter-2.0.dist-info/entry_points.txt",
                "[console_scripts]\nfmt = formatter.new:main\n",
            ),
        ])
        .build();
    wheels.child(filename).write_binary(&wheel)?;

    uv_snapshot!(context.filters(), context.tool_upgrade().arg("--all"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade formatter
      cause: Executable already exists: fmt (use `uv tool install --force` to overwrite)
    ");
    fmt.assert("my formatter");
    assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);
    uv_snapshot!(context.filters(), Command::new(bin.child(format!("formatter{}", std::env::consts::EXE_SUFFIX)).path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    v1
    ");

    // `tool install --upgrade` must leave the receipt and the unrelated file intact, too.
    uv_snapshot!(context.filters(), context.tool_install()
        .args(["--upgrade", "--no-index", "--find-links", "wheels", "formatter"]), @"
    exit_code: 2 (failure)
    ----- stderr -----
    Resolved 1 package in [TIME]
    Prepared 1 package in [TIME]
    error: Executable already exists: fmt (use `uv tool install --force` to overwrite)
    ");
    fmt.assert("my formatter");
    assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);

    fs_err::remove_file(&fmt)?;
    uv_snapshot!(context.filters(), context.tool_upgrade().arg("formatter")
        .env(EnvVars::PATH, bin.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Updated formatter v1.0 -> v2.0
     - formatter==1.0
     + formatter==2.0
    Installed 1 executable: fmt
    ");
    uv_snapshot!(context.filters(), Command::new(fmt.path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    v2
    ");
    assert!(
        !bin.child(format!("formatter{}", std::env::consts::EXE_SUFFIX))
            .exists()
    );
    Ok(())
}

/// Two new command names can collide even when neither existed before the upgrade.
#[test]
fn tool_upgrade_case_collision() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let bin = context.temp_dir.child("bin");
    let publish = |name: &str, version: &str, script: &str| -> Result<()> {
        let (filename, wheel) = WheelBuilder::new(&name.parse()?, &version.parse()?)
            .files(&[(&format!("{name}-{version}.data/scripts/{script}"), name)])
            .build();
        wheels.child(filename).write_binary(&wheel)?;
        Ok(())
    };
    publish("formatter", "1.0", "old")?;
    publish("extra", "1.0", "extra")?;
    context
        .tool_install()
        .args([
            "--no-index",
            "--find-links",
            "wheels",
            "--with-executables-from",
            "extra",
            "formatter",
        ])
        .assert()
        .success();

    publish("formatter", "2.0", "fmt")?;
    publish("extra", "2.0", "FMT")?;

    if bin.child("OLD").exists() {
        context
            .tool_upgrade()
            .arg("formatter")
            .assert()
            .failure()
            .stderr(predicate::str::contains("is provided by both"));
        bin.child("old").assert("formatter");
        bin.child("extra").assert("extra");
    } else {
        context.tool_upgrade().arg("formatter").assert().success();
        bin.child("fmt").assert("formatter");
        bin.child("FMT").assert("extra");
    }
    Ok(())
}

/// Refresh executables exported by a dependency even if the tool itself did not change.
#[test]
fn tool_upgrade_dependency_executables() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin = context.temp_dir.child("bin");
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/old", "old script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .args(["--with-executables-from", "extra", "simple-launcher==0.1.0"])
        .assert()
        .success();

    // Older receipts recorded providers only on their individual entrypoints.
    let receipt = context.read("tools/simple-launcher/uv-receipt.toml");
    context
        .temp_dir
        .child("tools/simple-launcher/uv-receipt.toml")
        .write_str(&receipt.replace("executable-packages = [\"extra\"]\n", ""))?;

    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"2.0".parse()?)
        .files(&[("extra-2.0.data/scripts/new", "new script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let new = bin.child("new");
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .arg("simple-launcher").env(EnvVars::PATH, bin.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Modified simple-launcher environment
     - extra==1.0
     + extra==2.0
    Installed 1 executable from `extra`: new
    Installed 1 executable: simple_launcher

    hint: `simple-launcher` is pinned to `0.1.0` (installed with an exact version pin); reinstall with `uv tool install simple-launcher@latest` to upgrade to a new version.
    ");
    new.assert("new script");
    uv_test::assert_path_missing(bin.child("old"));
    Ok(())
}

/// A rebuilt wheel can rename a command without changing the dependency's version.
#[test]
fn tool_upgrade_dependency_executables_reinstalled() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin = context.temp_dir.child("bin");
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/old", "old command")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .args(["--with-executables-from", "extra", "simple-launcher"])
        .assert()
        .success();
    bin.child("old").assert("old command");

    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/new", "replacement command")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    // Reinstall `extra` in the first phase and the tool itself in the shared-build phase.
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .args(["simple-launcher", "--no-cache", "--reinstall", "--no-build-isolation-package", "simple-launcher"])
        .env(EnvVars::PATH, bin.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Modified simple-launcher environment
     ~ extra==1.0
     ~ simple-launcher==0.1.0
    Installed 1 executable from `extra`: new
    Installed 1 executable: simple_launcher
    ");
    bin.child("new").assert("replacement command");
    uv_test::assert_path_missing(bin.child("old"));
    Ok(())
}

/// A provider's marker, including one from an override, can stop matching
/// when the tool changes interpreters.
#[test]
fn tool_upgrade_dependency_executables_marker() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&["3.12", "3.13"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let bin = context.temp_dir.child("bin");
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/fmt", "extra command")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"plugin".parse()?, &"1.0".parse()?).build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .temp_dir
        .child("overrides.txt")
        .write_str("plugin; python_version < '3.13'\n")?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .args([
            "--with-executables-from",
            "extra; python_version < '3.13'",
            "--with-executables-from",
            "plugin",
            "--overrides",
            "overrides.txt",
            "--python",
            "3.12",
            "simple-launcher",
        ])
        .assert()
        .success();
    bin.child("fmt").assert("extra command");

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .args(["simple-launcher", "--python", "3.13"]).env(EnvVars::PATH, bin.as_os_str()), @"
    exit_code: 0 (success)
    ----- stderr -----
    Prepared 1 package in [TIME]
    Installed 1 package in [TIME]
     + simple-launcher==0.1.0
    Installed 1 executable: simple_launcher
    Upgraded tool environment for `simple-launcher` to Python 3.13
    ");
    uv_test::assert_path_missing(bin.child("fmt"));
    context
        .tool_upgrade()
        .args(["simple-launcher", "--python", "3.12"])
        .assert()
        .success();
    bin.child("fmt").assert("extra command");
    Ok(())
}

/// Keep the requested provider even when an intermediate release has no commands.
#[test]
fn tool_upgrade_dependency_executables_restored() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin = context.temp_dir.child("bin");
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/fmt", "old script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .args(["--with-executables-from", "extra", "simple-launcher==0.1.0"])
        .assert()
        .success();
    bin.child("fmt").assert("old script");

    let mut upgrade = context.tool_upgrade();
    upgrade
        .arg("simple-launcher")
        .env(EnvVars::UV_PREVIEW_FEATURES, "tool-install-locks")
        .env(EnvVars::PATH, bin.as_os_str());
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"2.0".parse()?).build();
    wheels.child(filename).write_binary(&wheel)?;
    upgrade.assert().success();
    uv_test::assert_path_missing(bin.child("fmt"));

    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"3.0".parse()?)
        .files(&[("extra-3.0.data/scripts/fmt", "new script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    uv_snapshot!(context.filters(), upgrade, @"
    exit_code: 0 (success)
    ----- stderr -----
    Modified simple-launcher environment
     - extra==2.0
     + extra==3.0
    Installed 1 executable from `extra`: fmt
    Installed 1 executable: simple_launcher

    hint: `simple-launcher` is pinned to `0.1.0` (installed with an exact version pin); reinstall with `uv tool install simple-launcher@latest` to upgrade to a new version.
    ");
    bin.child("fmt").assert("new script");
    Ok(())
}

/// A dependency's new script must not displace an unrelated executable.
#[test]
fn tool_upgrade_dependency_executable_conflict() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    let bin = context.temp_dir.child("bin");
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/old", "old script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args(["--no-index", "--find-links", "wheels", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .args(["--with-executables-from", "extra", "simple-launcher"])
        .assert()
        .success();

    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"2.0".parse()?)
        .files(&[("extra-2.0.data/scripts/new", "new script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let new = bin.child("new");
    new.write_str("other script")?;
    uv_snapshot!(context.filters(), context.tool_upgrade().arg("simple-launcher"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade simple-launcher
      cause: Executable already exists: new (use `uv tool install --force` to overwrite)
    ");
    new.assert("other script");
    bin.child("old").assert("old script");

    Ok(())
}

/// The first phase renames the tool's command before the shared phase discovers
/// a conflict in a dependency's commands. The original launcher must still run.
#[test]
fn tool_upgrade_shared_build_executable_conflict() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let bin = context.temp_dir.child("bin");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .files(&[
            ("formatter/old.py", "def main(): print('v1')\n"),
            (
                "formatter-1.0.dist-info/entry_points.txt",
                "[console_scripts]\nformatter = formatter.old:main\n",
            ),
        ])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"1.0".parse()?)
        .files(&[("extra-1.0.data/scripts/old", "old script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args([
            "--no-index",
            "--find-links",
            "wheels",
            "--with-executables-from",
            "extra",
            "formatter",
        ])
        .assert()
        .success();
    let receipt = context.read("tools/formatter/uv-receipt.toml");

    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .files(&[("formatter-2.0.data/scripts/fmt", "renamed script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    let (filename, wheel) = WheelBuilder::new(&"extra".parse()?, &"2.0".parse()?)
        .files(&[("extra-2.0.data/scripts/new", "new script")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    bin.child("new").write_str("other script")?;

    uv_snapshot!(context.filters(), context.tool_upgrade()
        .args(["--no-build-isolation-package", "extra", "formatter"]), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to upgrade formatter
      cause: Executable already exists: new (use `uv tool install --force` to overwrite)
    ");
    bin.child("new").assert("other script");
    bin.child("old").assert("old script");
    assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);
    uv_snapshot!(context.filters(), Command::new(bin.child(format!("formatter{}", std::env::consts::EXE_SUFFIX)).path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    v1
    ");
    Ok(())
}

/// The shared phase can uninstall a script that changed owners in the isolated phase.
#[test]
fn tool_upgrade_shared_build_transfers_command() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let wheel = |name: &str, version: &str, command: &str| -> Result<()> {
        let script = format!("{name}-{version}.data/scripts/{command}");
        let (filename, wheel) = WheelBuilder::new(&name.parse()?, &version.parse()?)
            .files(&[(&script, name)])
            .build();
        wheels.child(filename).write_binary(&wheel)?;
        Ok(())
    };
    wheel("formatter", "1.0", "format")?;
    wheel("extra", "1.0", "fmt")?;
    context
        .tool_install()
        .args([
            "--no-index",
            "--find-links",
            "wheels",
            "--with-executables-from",
            "extra",
            "formatter",
        ])
        .assert()
        .success();
    let receipt = context.read("tools/formatter/uv-receipt.toml");

    wheel("formatter", "2.0", "fmt")?;
    wheel("extra", "2.0", "next")?;
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .args(["--no-build-isolation-package", "extra", "formatter"]), @"
    exit_code: 2 (failure)
    ----- stderr -----
    Updated formatter v1.0 -> v2.0
     - extra==1.0
     + extra==2.0
     - formatter==1.0
     + formatter==2.0
    error: Failed to upgrade formatter
      cause: Missing installed executable `fmt` for package `formatter`
    ");
    assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);
    context.temp_dir.child("bin/format").assert("formatter");
    context.temp_dir.child("bin/fmt").assert("extra");
    uv_test::assert_path_missing(context.temp_dir.child("bin/next"));
    Ok(())
}

/// A new Python interpreter requires replacing the entire tool environment.
#[test]
fn tool_upgrade_interpreter_executable_conflict() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&["3.12", "3.13"])
        .with_filtered_exe_suffix()
        .with_tool_dirs();
    context
        .tool_install()
        .args(["--python", "3.12", "--no-index", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .arg("simple-launcher")
        .assert()
        .success();
    let config = context.read("tools/simple-launcher/pyvenv.cfg");
    let alternate = context.temp_dir.child("alternate");
    let command = format!("simple_launcher{}", std::env::consts::EXE_SUFFIX);
    alternate.child(&command).write_str("other script")?;
    uv_snapshot!(context.filters(), context.tool_upgrade()
        .args(["--python", "3.13", "simple-launcher"])
        .env(EnvVars::UV_TOOL_BIN_DIR, alternate.as_os_str()), @"
    exit_code: 2 (failure)
    ----- stderr -----
    Prepared 1 package in [TIME]
    Installed 1 package in [TIME]
     + simple-launcher==0.1.0
    error: Failed to upgrade simple-launcher
      cause: Executable already exists: simple_launcher (use `uv tool install --force` to overwrite)
    ");
    alternate.child(&command).assert("other script");
    assert_eq!(context.read("tools/simple-launcher/pyvenv.cfg"), config);
    uv_snapshot!(context.filters(), Command::new(context.temp_dir.child("bin").child(command).path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    Hi from the simple launcher!
    ");
    Ok(())
}

/// If publishing a later command fails, restore the launchers along with the old interpreter.
#[test]
fn tool_upgrade_interpreter_partial_publication() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&["3.12", "3.13"]).with_tool_dirs();
    let wheels = context.temp_dir.child("wheels");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"1.0".parse()?)
        .files(&[("formatter-1.0.data/scripts/a", "original")])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    context
        .tool_install()
        .args([
            "--python",
            "3.12",
            "--no-index",
            "--find-links",
            "wheels",
            "formatter",
        ])
        .assert()
        .success();
    let receipt = context.read("tools/formatter/uv-receipt.toml");
    let config = context.read("tools/formatter/pyvenv.cfg");
    let (filename, wheel) = WheelBuilder::new(&"formatter".parse()?, &"2.0".parse()?)
        .files(&[
            ("formatter-2.0.data/scripts/a", "replacement"),
            ("formatter-2.0.data/scripts/b", "new"),
            ("formatter-2.0.data/scripts/c", "blocked"),
        ])
        .build();
    wheels.child(filename).write_binary(&wheel)?;
    // Even `--force` cannot replace a directory with a launcher.
    context.temp_dir.child("bin/c").create_dir_all()?;
    uv_snapshot!(context.filters(), context.tool_install()
        .args(["--force", "--upgrade", "--python", "3.13", "--no-index", "--find-links", "wheels", "formatter"]), @"
    exit_code: 2 (failure)
    ----- stderr -----
    Resolved 1 package in [TIME]
    Prepared 1 package in [TIME]
    Installed 1 package in [TIME]
     + formatter==2.0
    error: Cannot replace executable at `bin/c`
    ");

    context.temp_dir.child("bin/a").assert("original");
    uv_test::assert_path_missing(context.temp_dir.child("bin/b"));
    context
        .temp_dir
        .child("bin/c")
        .assert(predicate::path::is_dir());
    assert_eq!(context.read("tools/formatter/uv-receipt.toml"), receipt);
    assert_eq!(context.read("tools/formatter/pyvenv.cfg"), config);
    Ok(())
}
