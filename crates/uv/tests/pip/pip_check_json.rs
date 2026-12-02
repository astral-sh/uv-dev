use std::path::{Path, PathBuf};

use anyhow::Result;
use assert_cmd::assert::OutputAssertExt;
use assert_fs::fixture::{FileWriteStr, PathChild};
use indoc::indoc;

use uv_fs::write_atomic_sync;
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_static::EnvVars;
use uv_test::packse::WheelBuilder;
use uv_test::{TestContext, copy_dir_ignore, uv_snapshot};

fn parse_check(contents: &[u8]) -> Result<serde_json::Value> {
    Ok(serde_json::from_slice(contents)?)
}

fn install_wheel(
    context: &TestContext,
    name: &str,
    version: &str,
    target: Option<&Path>,
) -> Result<PathBuf> {
    let name = name.parse::<PackageName>()?;
    let version = version.parse::<Version>()?;
    let (filename, contents) = WheelBuilder::new(&name, &version).build();
    let wheel = context.temp_dir.child(filename);
    fs_err::write(&wheel, contents)?;
    let mut install = context.pip_install();
    install.args(["--offline", "--no-index", "--no-deps"]);
    if let Some(target) = target {
        install.arg("--target").arg(target);
    }
    install.arg(wheel.path()).assert().success();
    let site_packages = target.map_or_else(|| context.site_packages(), Path::to_path_buf);
    Ok(site_packages.join(format!("{}-{version}.dist-info", name.as_dist_info_name())))
}

fn write_metadata(path: &Path, name: &str, version: &str, extra: &str) -> Result<()> {
    // Installed metadata can be hardlinked to the wheel cache.
    write_atomic_sync(
        path.join("METADATA"),
        format!("Metadata-Version: 2.3\nName: {name}\nVersion: {version}\n{extra}\n"),
    )?;
    Ok(())
}

#[test]
fn pip_check_json_empty_and_preview() {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();

    let output = uv_snapshot!(context.filters(), context.pip_check()
        .args(["--offline", "--output-format", "json"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 0,
      "diagnostics": []
    }

    ----- stderr -----
    warning: The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features json-output` to disable this warning.
    "#);
    let acknowledged = context
        .pip_check()
        .args([
            "--offline",
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success()
        .stderr("");
    assert_eq!(acknowledged.get_output().stdout, output.stdout);

    uv_snapshot!(context.pip_check().args(["--offline", "--output-format", "text"]), @"
    exit_code: 0 (success)
    ----- stderr -----
    Checked 0 packages in [TIME]
    All installed packages are compatible
    ");
}

#[test]
fn pip_check_json_all_diagnostics() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let mixed = install_wheel(&context, "diag-mixed", "1.0.0", None)?;
    let installed = install_wheel(&context, "diag-installed", "2.0.0", None)?;
    // Only the complete row describes a wheel tag. The incomplete row reaches
    // the ABI comparison, but its unrecognized platform cannot establish a closer match.
    write_atomic_sync(
        installed.join("WHEEL"),
        indoc! {"
            Wheel-Version: 1.0
            Root-Is-Purelib: true
            Tag: cp315-none-win_amd64
            Tag: cp311-cp312-secret_platform
        "},
    )?;
    let metadata = install_wheel(&context, "diag-metadata", "1.0.0", None)?;
    let tags = install_wheel(&context, "diag-tags", "1.0.0", None)?;
    install_wheel(&context, "diag-duplicate", "1.0.0", None)?;
    let duplicate_target = context.temp_dir.child("duplicate-install");
    let duplicate = install_wheel(
        &context,
        "diag-duplicate",
        "2.0.0",
        Some(duplicate_target.path()),
    )?;
    copy_dir_ignore(
        duplicate,
        context
            .site_packages()
            .join("diag_duplicate-2.0.0.dist-info"),
    )?;

    write_metadata(
        &mixed,
        "diag-mixed",
        "1.0.0",
        indoc! {r#"
            Requires-Python: >=99
            Requires-Dist: diag-missing-z >=2
            Requires-Dist: diag-installed <2
            Requires-Dist: diag-missing-a ; sys_platform == "win32"
            Requires-Dist: diag-skipped ; sys_platform != "win32"
            Requires-Dist: diag-extra ; extra == "speed"
        "#},
    )?;
    write_atomic_sync(
        mixed.join("WHEEL"),
        indoc! {"
            Wheel-Version: 1.0
            Root-Is-Purelib: true
            Tag: cp311-cp311-linux_x86_64
            Tag: cp310-none-win_amd64
            Tag: cp311-secret_canary-any
        "},
    )?;
    fs_err::remove_file(metadata.join("METADATA"))?;
    fs_err::remove_file(tags.join("WHEEL"))?;
    let metadata_before = fs_err::read(mixed.join("METADATA"))?;
    let wheel_before = fs_err::read(mixed.join("WHEEL"))?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
        "--python-version", "3.11", "--python-platform", "x86_64-pc-windows-msvc",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.11.0",
        "python-platform": "x86_64-pc-windows-msvc"
      },
      "packages-checked": 6,
      "diagnostics": [
        {
          "package": "diag-duplicate",
          "kind": "duplicate-package",
          "paths": [
            "[SITE_PACKAGES]/diag_duplicate-1.0.0.dist-info",
            "[SITE_PACKAGES]/diag_duplicate-2.0.0.dist-info"
          ]
        },
        {
          "package": "diag-installed",
          "kind": "incompatible-wheel",
          "reason": "python",
          "target-tag": "cp311-cp311-win_amd64",
          "wheel-tags": [
            "cp315-none-win_amd64"
          ]
        },
        {
          "package": "diag-metadata",
          "kind": "metadata-unavailable",
          "path": "[SITE_PACKAGES]/diag_metadata-1.0.0.dist-info"
        },
        {
          "package": "diag-mixed",
          "kind": "incompatible-dependency",
          "requirement": "diag-installed<2",
          "installed-version": "2.0.0"
        },
        {
          "package": "diag-mixed",
          "kind": "incompatible-wheel",
          "reason": "platform",
          "target-tag": "cp311-cp311-win_amd64",
          "wheel-tags": [
            "cp310-none-win_amd64",
            "cp311-cp311-linux_x86_64"
          ]
        },
        {
          "package": "diag-mixed",
          "kind": "incompatible-python-version",
          "requires-python": ">=99",
          "target-version": "3.11.0"
        },
        {
          "package": "diag-mixed",
          "kind": "missing-dependency",
          "requirement": "diag-missing-a ; sys_platform == 'win32'"
        },
        {
          "package": "diag-mixed",
          "kind": "missing-dependency",
          "requirement": "diag-missing-z>=2"
        },
        {
          "package": "diag-tags",
          "kind": "tags-unavailable",
          "path": "[SITE_PACKAGES]/diag_tags-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert_eq!(fs_err::read(mixed.join("METADATA"))?, metadata_before);
    assert_eq!(fs_err::read(mixed.join("WHEEL"))?, wheel_before);
    Ok(())
}

#[test]
fn pip_check_json_configured_target() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let package = install_wheel(&context, "diag-python", "1.0.0", None)?;
    write_metadata(
        &package,
        "diag-python",
        "1.0.0",
        "Requires-Python: >=3.12\n",
    )?;
    let compatible = context
        .pip_check()
        .args([
            "--offline",
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success();
    let compatible = parse_check(&compatible.get_output().stdout)?;

    context.temp_dir.child("uv.toml").write_str(indoc! {r#"
        [pip]
        python-version = "3.11"
        python-platform = "linux"
    "#})?;
    let incompatible = context
        .pip_check()
        .args([
            "--offline",
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .code(1)
        .stderr("");
    let incompatible = parse_check(&incompatible.get_output().stdout)?;
    assert_eq!(incompatible["environment"], compatible["environment"]);
    assert_eq!(
        incompatible["target"],
        serde_json::json!({"python-version": "3.11.0", "python-platform": "linux"})
    );
    assert_eq!(
        incompatible["diagnostics"],
        serde_json::json!([{
            "package": "diag-python",
            "kind": "incompatible-python-version",
            "requires-python": ">=3.12",
            "target-version": incompatible["target"]["python-version"],
        }])
    );

    let overridden = context
        .pip_check()
        .args([
            "--offline",
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .args(["--python-version", "3.12", "--python-platform", "windows"])
        .assert()
        .success();
    let overridden = parse_check(&overridden.get_output().stdout)?;
    assert_eq!(
        overridden["target"],
        serde_json::json!({"python-version": "3.12.0", "python-platform": "windows"})
    );
    Ok(())
}

#[test]
fn pip_check_json_redacts_repaired_metadata_values() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let metadata = package.join("METADATA");
    write_metadata(
        &package,
        "diag-values",
        "1.0.0",
        indoc! {r"
            Requires-Dist: diag-direct @ 'https://user:check-secret@example.com/diag_direct-1.0.0-py3-none-any.whl?X-Amz-Signature=signature-secret'
            Provides-Extra: https://user:extra-secret@example.com/private.whl?sig=extra-signature
        "},
    )?;
    let original = fs_err::read(&metadata)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]).env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "missing-dependency",
          "requirement": "diag-direct @ https://user:****@example.com/diag_direct-1.0.0-py3-none-any.whl?X-Amz-Signature=****"
        }
      ]
    }

    ----- stderr -----
    WARN Fixing invalid requirement by removing stray quotes
    WARN Ignoring invalid extra in metadata for `diag-values`
    "#);
    assert_eq!(fs_err::read(&metadata)?, original);
    Ok(())
}

#[test]
fn pip_check_json_invalid_name() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let metadata = package.join("METADATA");
    write_metadata(
        &package,
        "https://user:invalid-name-secret@example.com/",
        "1.0.0",
        "",
    )?;
    let original = fs_err::read(&metadata)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]).env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "metadata-unavailable",
          "path": "[SITE_PACKAGES]/diag_values-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert_eq!(fs_err::read(&metadata)?, original);
    Ok(())
}

#[test]
fn pip_check_json_invalid_version() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let metadata = package.join("METADATA");
    write_metadata(&package, "diag-values", "invalid-version-secret", "")?;
    let original = fs_err::read(&metadata)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]).env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "metadata-unavailable",
          "path": "[SITE_PACKAGES]/diag_values-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert_eq!(fs_err::read(&metadata)?, original);
    Ok(())
}

#[test]
fn pip_check_json_invalid_requires_python() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let metadata = package.join("METADATA");
    write_metadata(
        &package,
        "diag-values",
        "1.0.0",
        "Requires-Python: invalid-python-secret\n",
    )?;
    let original = fs_err::read(&metadata)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]).env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "metadata-unavailable",
          "path": "[SITE_PACKAGES]/diag_values-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert_eq!(fs_err::read(&metadata)?, original);
    Ok(())
}

#[test]
fn pip_check_json_invalid_requires_dist() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let metadata = package.join("METADATA");
    write_metadata(
        &package,
        "diag-values",
        "1.0.0",
        "Requires-Dist: diag-direct ; invalid-requirement-secret == 'value'\n",
    )?;
    let original = fs_err::read(&metadata)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]).env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "metadata-unavailable",
          "path": "[SITE_PACKAGES]/diag_values-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert_eq!(fs_err::read(&metadata)?, original);
    Ok(())
}

#[test]
fn pip_check_json_unreadable_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let metadata = package.join("METADATA");
    fs_err::remove_file(&metadata)?;
    fs_err::create_dir(&metadata)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "metadata-unavailable",
          "path": "[SITE_PACKAGES]/diag_values-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert!(metadata.is_dir());
    Ok(())
}

#[test]
fn pip_check_json_invalid_wheel_tag() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    let wheel = package.join("WHEEL");
    write_atomic_sync(
        &wheel,
        "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: invalid-wheel-secret-canary\n",
    )?;
    let contents = fs_err::read(&wheel)?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]).env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "tags-unavailable",
          "path": "[SITE_PACKAGES]/diag_values-1.0.0.dist-info"
        }
      ]
    }
    "#);
    assert_eq!(fs_err::read(&wheel)?, contents);
    Ok(())
}

#[test]
fn pip_check_json_quiet() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-quiet", "1.0.0", None)?;
    write_metadata(
        &package,
        "diag-quiet",
        "1.0.0",
        "Requires-Dist: diag-missing\n",
    )?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output", "-q",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "environment": {
        "path": "[VENV]/",
        "python": {
          "key": "cpython-3.12.[X]-[PLATFORM]",
          "path": "[VENV]/[BIN]/[PYTHON]",
          "version": "3.12.[X]",
          "implementation": "cpython"
        }
      },
      "target": {
        "python-version": "3.12.[X]",
        "python-platform": null
      },
      "packages-checked": 1,
      "diagnostics": [
        {
          "package": "diag-quiet",
          "kind": "missing-dependency",
          "requirement": "diag-missing"
        }
      ]
    }
    "#);

    Ok(())
}

#[test]
fn pip_check_json_setup_error_has_no_report() {
    let context = uv_test::test_context!("3.12");
    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output", "--python", "./missing-python", "--no-python-downloads",
    ]), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: No virtual environment or system Python installation found for path `./missing-python`; run `uv venv` to create an environment
    ");
}

#[test]
fn pip_check_jsonl() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = install_wheel(&context, "diag-values", "1.0.0", None)?;
    write_metadata(
        &package,
        "diag-values",
        "1.0.0",
        "Requires-Dist: diag-missing\n",
    )?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--output-format", "jsonl", "--preview-features", "jsonl",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {"type":"result","protocol-version":1,"outcome":"completed","exit-code":1,"data":{"schema":{"version":"preview"},"environment":{"path":"[VENV]/","python":{"key":"cpython-3.12.[X]-[PLATFORM]","path":"[VENV]/[BIN]/[PYTHON]","version":"3.12.[X]","implementation":"cpython"}},"target":{"python-version":"3.12.[X]","python-platform":null},"packages-checked":1,"diagnostics":[{"package":"diag-values","kind":"missing-dependency","requirement":"diag-missing"}]}}
    "#);
    Ok(())
}
