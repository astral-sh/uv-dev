use anyhow::Result;
use assert_cmd::assert::OutputAssertExt;
use assert_fs::fixture::{ChildPath, FileWriteStr, PathChild};
use indoc::indoc;

use uv_static::EnvVars;
use uv_test::{TestContext, uv_snapshot};

const WHEEL: &str = "Wheel-Version: 1.0\nTag: py3-none-any\n";

fn write_distribution(context: &TestContext, directory: &str, metadata: &str) -> Result<ChildPath> {
    let path = ChildPath::new(context.site_packages()).child(directory);
    path.child("WHEEL").write_str(WHEEL)?;
    path.child("METADATA").write_str(metadata)?;
    Ok(path)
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 0,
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
    let packages = ChildPath::new(context.site_packages());
    let installed = packages.child("diag_installed-2.0.0.dist-info");
    installed.child("METADATA").write_str(indoc! {"
        Metadata-Version: 2.3
        Name: diag-installed
        Version: 2.0.0
    "})?;
    // The incomplete row's matching Python tag should not affect the diagnosis.
    installed.child("WHEEL").write_str(indoc! {"
        Wheel-Version: 1.0
        Root-Is-Purelib: true
        Tag: cp315-none-win_amd64
        Tag: cp311-cp312-secret_platform
    "})?;
    packages
        .child("diag_metadata-1.0.0.dist-info/WHEEL")
        .write_str(WHEEL)?;
    packages
        .child("diag_tags-1.0.0.dist-info/METADATA")
        .write_str(indoc! {"
        Metadata-Version: 2.3
        Name: diag-tags
        Version: 1.0.0
    "})?;
    for version in ["1.0.0", "2.0.0"] {
        write_distribution(
            &context,
            &format!("diag_duplicate-{version}.dist-info"),
            &format!("Metadata-Version: 2.3\nName: diag-duplicate\nVersion: {version}\n"),
        )?;
    }

    let mixed = packages.child("diag_mixed-1.0.0.dist-info");
    mixed.child("METADATA").write_str(indoc! {r#"
        Metadata-Version: 2.3
        Name: diag-mixed
        Version: 1.0.0
        Requires-Python: >=99
        Requires-Dist: diag-missing-z >=2
        Requires-Dist: diag-installed <2
        Requires-Dist: diag-missing-a ; sys_platform == "win32"
        Requires-Dist: diag-skipped ; sys_platform != "win32"
        Requires-Dist: diag-extra ; extra == "speed"
    "#})?;
    mixed.child("WHEEL").write_str(indoc! {"
        Wheel-Version: 1.0
        Root-Is-Purelib: true
        Tag: cp311-cp311-linux_x86_64
        Tag: cp310-none-win_amd64
        Tag: cp311-secret_canary-any
    "})?;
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
        "python_version": "3.11.0",
        "python_platform": "x86_64-pc-windows-msvc"
      },
      "packages_checked": 6,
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
          "target_tag": "cp311-cp311-win_amd64",
          "wheel_tags": [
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
          "requirement": {
            "name": "diag-installed",
            "source": {
              "kind": "registry",
              "specifier": "<2"
            }
          },
          "installed_version": "2.0.0"
        },
        {
          "package": "diag-mixed",
          "kind": "incompatible-wheel",
          "reason": "platform",
          "target_tag": "cp311-cp311-win_amd64",
          "wheel_tags": [
            "cp310-none-win_amd64",
            "cp311-cp311-linux_x86_64"
          ]
        },
        {
          "package": "diag-mixed",
          "kind": "incompatible-python-version",
          "requires_python": ">=99",
          "target_version": "3.11.0"
        },
        {
          "package": "diag-mixed",
          "kind": "missing-dependency",
          "requirement": {
            "name": "diag-missing-a",
            "marker": "sys_platform == 'win32'",
            "source": {
              "kind": "registry",
              "specifier": ""
            }
          }
        },
        {
          "package": "diag-mixed",
          "kind": "missing-dependency",
          "requirement": {
            "name": "diag-missing-z",
            "source": {
              "kind": "registry",
              "specifier": ">=2"
            }
          }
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
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    write_distribution(
        &context,
        "diag_python-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-python
            Version: 1.0.0
            Requires-Python: >=3.12
        "},
    )?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
      "diagnostics": []
    }
    "#);

    context.temp_dir.child("uv.toml").write_str(indoc! {r#"
        [pip]
        python-version = "3.11"
        python-platform = "linux"
    "#})?;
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
        "python_version": "3.11.0",
        "python_platform": "linux"
      },
      "packages_checked": 1,
      "diagnostics": [
        {
          "package": "diag-python",
          "kind": "incompatible-python-version",
          "requires_python": ">=3.12",
          "target_version": "3.11.0"
        }
      ]
    }
    "#);

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--offline", "--output-format", "json", "--preview-features", "json-output",
        "--python-version", "3.13", "--python-platform", "windows",
    ]), @r#"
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
        "python_version": "3.13.0",
        "python_platform": "windows"
      },
      "packages_checked": 1,
      "diagnostics": []
    }
    "#);
    Ok(())
}

#[test]
fn pip_check_json_redacts_repaired_metadata_values() -> Result<()> {
    let context = uv_test::test_context!("3.12")
        .with_filtered_python_keys()
        .with_filtered_python_names()
        .with_filtered_virtualenv_bin()
        .with_filtered_exe_suffix();
    let package = write_distribution(
        &context,
        "diag_values-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-values
            Version: 1.0.0
            Requires-Dist: diag-direct[fast] @ 'https://user-secret:check-secret@example.com/diag_direct-1.0.0-py3-none-any.whl?X-Amz-Signature=signature-secret&custom=query-secret#private=fragment-secret'
            Provides-Extra: https://user:extra-secret@example.com/private.whl?sig=extra-signature
        "},
    )?;
    let metadata = package.join("METADATA");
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
      "diagnostics": [
        {
          "package": "diag-values",
          "kind": "missing-dependency",
          "requirement": {
            "name": "diag-direct",
            "extras": [
              "fast"
            ],
            "source": {
              "kind": "url",
              "url": "https://example.com/diag_direct-1.0.0-py3-none-any.whl"
            }
          }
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
    let package = write_distribution(
        &context,
        "diag_values-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: https://user:invalid-name-secret@example.com/
            Version: 1.0.0
        "},
    )?;
    let metadata = package.join("METADATA");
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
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
    let package = write_distribution(
        &context,
        "diag_values-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-values
            Version: invalid-version-secret
        "},
    )?;
    let metadata = package.join("METADATA");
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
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
    let package = write_distribution(
        &context,
        "diag_values-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-values
            Version: 1.0.0
            Requires-Python: invalid-python-secret
        "},
    )?;
    let metadata = package.join("METADATA");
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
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
    let package = write_distribution(
        &context,
        "diag_values-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-values
            Version: 1.0.0
            Requires-Dist: diag-direct ; invalid-requirement-secret == 'value'
        "},
    )?;
    let metadata = package.join("METADATA");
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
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
    let package = ChildPath::new(context.site_packages()).child("diag_values-1.0.0.dist-info");
    package.child("WHEEL").write_str(WHEEL)?;
    let metadata = package.join("METADATA");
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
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
    let package = ChildPath::new(context.site_packages()).child("diag_values-1.0.0.dist-info");
    package.child("METADATA").write_str(indoc! {"
        Metadata-Version: 2.3
        Name: diag-values
        Version: 1.0.0
    "})?;
    let wheel = package.child("WHEEL");
    wheel.write_str(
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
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
    write_distribution(
        &context,
        "diag_quiet-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-quiet
            Version: 1.0.0
            Requires-Dist: diag-missing
        "},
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
        "python_version": "3.12.[X]",
        "python_platform": null
      },
      "packages_checked": 1,
      "diagnostics": [
        {
          "package": "diag-quiet",
          "kind": "missing-dependency",
          "requirement": {
            "name": "diag-missing",
            "source": {
              "kind": "registry",
              "specifier": ""
            }
          }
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
    write_distribution(
        &context,
        "diag_values-1.0.0.dist-info",
        indoc! {r"
            Metadata-Version: 2.3
            Name: diag-values
            Version: 1.0.0
            Requires-Dist: diag-missing
        "},
    )?;

    uv_snapshot!(context.filters(), context.pip_check().args([
        "--output-format", "jsonl", "--preview-features", "jsonl",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"pip check","producer":{"version":"[VERSION]"},"outcome":"completed","exit_code":1,"data":{"schema":{"version":"preview"},"environment":{"path":"[VENV]/","python":{"key":"cpython-3.12.[X]-[PLATFORM]","path":"[VENV]/[BIN]/[PYTHON]","version":"3.12.[X]","implementation":"cpython"}},"target":{"python_version":"3.12.[X]","python_platform":null},"packages_checked":1,"diagnostics":[{"package":"diag-values","kind":"missing-dependency","requirement":{"name":"diag-missing","source":{"kind":"registry","specifier":""}}}]}}
    "#);
    Ok(())
}
