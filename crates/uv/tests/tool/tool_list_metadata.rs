use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use assert_cmd::assert::OutputAssertExt;
use fs_err as fs;
use indoc::indoc;
use serde_json::{Value, json};
use uv_redacted::SafeUrl as Url;

use uv_fs::{PortablePathBuf, Simplified};
use uv_static::EnvVars;
use uv_test::{TestContext, make_project, site_packages_path, uv_snapshot};

fn tool_context() -> TestContext {
    uv_test::test_context_with_versions!(&["3.12"])
        .with_tool_dirs()
        .with_filtered_python_keys()
        .with_filter((r"(/tools/[a-z0-9-]+)/(?:bin|Scripts)/", "$1/[BIN]/"))
        .with_filtered_python_names()
        .with_filtered_exe_suffix()
        .with_env(EnvVars::UV_NO_CONFIG, "1")
        .with_env(EnvVars::UV_NO_BUILD, "1")
        .with_env(EnvVars::UV_OFFLINE, "1")
}

/// Create a real, empty tool environment and an inert receipt. No entry point is installed or run.
fn create_tool(context: &TestContext, name: &str, requirements: &str) -> Result<PathBuf> {
    let tool = context.temp_dir.join("tools").join(name);
    fs::create_dir_all(context.temp_dir.join("tools"))?;
    context
        .venv()
        .arg(&tool)
        .args(["--python", "3.12", "--no-project"])
        .assert()
        .success();

    let entrypoint = context
        .temp_dir
        .join("bin")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    fs::write(
        tool.join("uv-receipt.toml"),
        format!(
            "[tool]\nrequirements = {requirements}\nentrypoints = [{{ name = {name:?}, install-path = {}, from = {name:?} }}]\n",
            serde_json::to_string(&entrypoint.to_string_lossy())?,
        ),
    )?;
    Ok(site_packages_path(&tool, "python3.12"))
}

fn write_distribution(
    site_packages: &Path,
    name: &str,
    version: &str,
    direct_url: Option<Value>,
) -> Result<PathBuf> {
    let dist_info = site_packages.join(format!("{}-{version}.dist-info", name.replace('-', "_")));
    fs::create_dir_all(&dist_info)?;
    fs::write(
        dist_info.join("METADATA"),
        format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"),
    )?;
    if let Some(direct_url) = direct_url {
        fs::write(
            dist_info.join("direct_url.json"),
            serde_json::to_vec(&direct_url)?,
        )?;
    }
    Ok(dist_info)
}

fn local_source(path: &Path, editable: bool) -> Result<Value> {
    let url = Url::from_file_path(path).map_err(|()| anyhow::anyhow!("invalid fixture path"))?;
    Ok(json!({ "url": url.to_string(), "dir_info": { "editable": editable } }))
}

#[test]
fn tool_list_requirement_sources() -> Result<()> {
    let context = tool_context();
    let archive = serde_json::to_string(&context.temp_dir.join("local archive.whl"))?;
    let installed = create_tool(
        &context,
        "fixture",
        &format!(
            r#"[
            {{ name = "fixture", url = "https://secret:secret@example.com/fixture.whl?token=secret#secret" }},
            {{ name = "fixture", extras = ["async"], marker = "python_version >= '3.10'", specifier = ">=1,<2", index = "https://secret@example.com/simple?token=secret#secret" }},
            {{ name = "dependency", git = "https://secret:secret@example.com/repo?branch=main&subdirectory=src&token=secret#0123456789abcdef0123456789abcdef01234567" }},
            {{ name = "local", path = {archive} }},
        ]"#
        ),
    )?;
    write_distribution(&installed, "fixture", "1.0", None)?;
    let output = uv_snapshot!(context.filters(), context.tool_list().args([
        "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "outdated_only": false,
      "tools": [
        {
          "name": "fixture",
          "version": "1.0",
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/fixture",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/fixture/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "fixture",
              "path": "[TEMP_DIR]/bin/fixture"
            }
          ],
          "requirement": {
            "name": "fixture",
            "source": {
              "kind": "url",
              "url": "https://example.com/fixture.whl"
            }
          },
          "with": [
            {
              "name": "fixture",
              "extras": [
                "async"
              ],
              "marker": "python_full_version >= '3.10'",
              "source": {
                "kind": "registry",
                "specifier": ">=1,<2",
                "index": "https://example.com/simple"
              }
            },
            {
              "name": "dependency",
              "source": {
                "kind": "git",
                "url": "https://example.com/repo",
                "reference": {
                  "kind": "branch",
                  "value": "main"
                },
                "commit": "0123456789abcdef0123456789abcdef01234567",
                "subdirectory": "src",
                "lfs": false
              }
            },
            {
              "name": "local",
              "source": {
                "kind": "path",
                "path": "[TEMP_DIR]/local archive.whl"
              }
            }
          ]
        }
      ],
      "skipped": []
    }
    "#);
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let specifier = report["tools"][0]["with"][0]["source"]["specifier"]
        .as_str()
        .context("missing registry specifier")?
        .parse::<uv_pep440::VersionSpecifiers>()?;
    assert!(specifier.contains(&"1.0".parse()?));
    assert!(!specifier.contains(&"2.0".parse()?));
    Ok(())
}

#[test]
fn tool_list_installed_sources() -> Result<()> {
    let context = tool_context();

    let registry = create_tool(&context, "registry", r#"[{ name = "registry" }]"#)?;
    write_distribution(&registry, "registry", "1.0", None)?;

    // An editable receipt must not override the current non-editable installation.
    let stale_source = serde_json::to_string(&context.temp_dir.join("stale-source"))?;
    let regular = create_tool(
        &context,
        "regular",
        &format!(r#"[{{ name = "regular", editable = {stale_source} }}]"#),
    )?;
    write_distribution(
        &regular,
        "regular",
        "2.0",
        Some(local_source(
            &context.temp_dir.join("regular-source"),
            false,
        )?),
    )?;

    let remote = create_tool(&context, "remote", r#"[{ name = "remote" }]"#)?;
    write_distribution(
        &remote,
        "remote",
        "3.0",
        Some(json!({
            "url": "https://example.invalid/fixture",
            "dir_info": { "editable": true }
        })),
    )?;

    // The receipt is deliberately stale, and the actual source no longer exists.
    let editable = create_tool(
        &context,
        "editable",
        r#"[{ name = "editable", specifier = "==99" }]"#,
    )?;
    let missing_source = context.temp_dir.join("source tree").join("é");
    assert!(!missing_source.exists());
    write_distribution(
        &editable,
        "editable",
        "4.0",
        Some(local_source(&missing_source, true)?),
    )?;

    let legacy = create_tool(&context, "legacy-tool", r#"[{ name = "legacy-tool" }]"#)?;
    let legacy_source = context.temp_dir.join("legacy-source");
    let egg_info = legacy_source.join("legacy_tool.egg-info");
    fs::create_dir_all(&egg_info)?;
    fs::write(
        egg_info.join("PKG-INFO"),
        "Metadata-Version: 1.2\nName: legacy-tool\nVersion: 5.0\n",
    )?;
    fs::write(
        legacy.join("legacy-tool.egg-link"),
        format!("{}\n", legacy_source.simplified_display()),
    )?;

    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stdout -----
    editable v4.0 (editable from [TEMP_DIR]/source tree/é)
    - editable
    legacy-tool v5.0 (editable from [TEMP_DIR]/legacy-source)
    - legacy-tool
    registry v1.0
    - registry
    regular v2.0
    - regular
    remote v3.0
    - remote
    ");

    uv_snapshot!(context.filters(), context.tool_list().args([
        "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "outdated_only": false,
      "tools": [
        {
          "name": "editable",
          "version": "4.0",
          "editable_project_location": {
            "path": "[TEMP_DIR]/source tree/é"
          },
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/editable",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/editable/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "editable",
              "path": "[TEMP_DIR]/bin/editable"
            }
          ],
          "requirement": {
            "name": "editable",
            "source": {
              "kind": "registry",
              "specifier": "==99"
            }
          },
          "with": []
        },
        {
          "name": "legacy-tool",
          "version": "5.0",
          "editable_project_location": {
            "path": "[TEMP_DIR]/legacy-source"
          },
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/legacy-tool",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/legacy-tool/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "legacy-tool",
              "path": "[TEMP_DIR]/bin/legacy-tool"
            }
          ],
          "requirement": {
            "name": "legacy-tool",
            "source": {
              "kind": "registry",
              "specifier": ""
            }
          },
          "with": []
        },
        {
          "name": "registry",
          "version": "1.0",
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/registry",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/registry/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "registry",
              "path": "[TEMP_DIR]/bin/registry"
            }
          ],
          "requirement": {
            "name": "registry",
            "source": {
              "kind": "registry",
              "specifier": ""
            }
          },
          "with": []
        },
        {
          "name": "regular",
          "version": "2.0",
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/regular",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/regular/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "regular",
              "path": "[TEMP_DIR]/bin/regular"
            }
          ],
          "requirement": {
            "name": "regular",
            "source": {
              "kind": "directory",
              "path": "[TEMP_DIR]/stale-source",
              "editable": true,
              "virtual": false
            }
          },
          "with": []
        },
        {
          "name": "remote",
          "version": "3.0",
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/remote",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/remote/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "remote",
              "path": "[TEMP_DIR]/bin/remote"
            }
          ],
          "requirement": {
            "name": "remote",
            "source": {
              "kind": "registry",
              "specifier": ""
            }
          },
          "with": []
        }
      ],
      "skipped": []
    }
    "#);

    Ok(())
}

#[test]
fn tool_list_editable_show_flags() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(
        &context,
        "fixture",
        r#"[{ name = "fixture", specifier = "==99", extras = ["extra"] }, { name = "helper", specifier = "==2" }]"#,
    )?;
    write_distribution(
        &installed,
        "fixture",
        "1.0",
        Some(local_source(&context.temp_dir.join("source"), true)?),
    )?;

    uv_snapshot!(context.filters(), context.tool_list()
        .args(["--show-paths", "--show-version-specifiers", "--show-extras", "--show-with", "--show-python"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    fixture v1.0 (editable from [TEMP_DIR]/source) [required: ==99] [extras: extra] [with: helper==2] [CPython 3.12.[X]] ([TEMP_DIR]/tools/fixture)
    - fixture ([TEMP_DIR]/bin/fixture)
    ");

    Ok(())
}

#[test]
fn tool_list_selects_first_installed_distribution() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;
    write_distribution(&installed, "fixture", "1.0", None)?;
    write_distribution(
        &installed,
        "fixture",
        "2.0",
        Some(local_source(&context.temp_dir.join("other-source"), true)?),
    )?;

    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stdout -----
    fixture v1.0
    - fixture
    ");

    // The version-only accessor used by `uv tool run` retains the same selection.
    uv_snapshot!(context.filters(), context.tool_run(), @"
    exit_code: 2 (failure)
    ----- stdout -----
    Provide a command to run with `uv tool run <command>`.

    The following tools are installed:

    - fixture v1.0

    See `uv tool run --help` for more information.
    ");

    Ok(())
}

#[test]
fn tool_list_missing_installed_distribution() -> Result<()> {
    let context = tool_context();
    create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;

    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stderr -----
    Failed find package `fixture` in tool environment
    ");

    Ok(())
}

#[test]
fn tool_list_preserves_environment_scan_errors() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;
    write_distribution(&installed, "fixture", "1.0", None)?;
    let broken = write_distribution(&installed, "broken", "1.0", None)?;
    fs::create_dir(broken.join("uv_cache.json"))?;

    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stderr -----
    Failed to read tool environment packages at `[TEMP_DIR]/tools/fixture`: Failed to read metadata from: [TEMP_DIR]/tools/fixture/[PYTHON-LIB]/site-packages/broken-1.0.dist-info
    ");

    Ok(())
}

#[test]
fn tool_list_skips_tool_with_malformed_direct_url_json() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;
    let distribution = write_distribution(&installed, "fixture", "1.0", None)?;
    fs::write(distribution.join("direct_url.json"), "{")?;

    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stderr -----
    Failed to read tool environment packages at `[TEMP_DIR]/tools/fixture`: Failed to read metadata from: [TEMP_DIR]/tools/fixture/[PYTHON-LIB]/site-packages/fixture-1.0.dist-info
    ");

    Ok(())
}

#[test]
fn tool_list_editable_source_is_single_line() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;
    let source = context
        .temp_dir
        .join("source-\x1b[31mred\x1b[0m\n\r\t\u{85}\u{2028}\u{2029}\x7f");
    write_distribution(
        &installed,
        "fixture",
        "1.0",
        Some(local_source(&source, true)?),
    )?;

    let output = context.tool_list().args(["--color", "never"]).output()?;
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout)?,
        format!(
            "fixture v1.0 (editable from {}red\\n\\r\\t\\u{{85}}\\u{{2028}}\\u{{2029}})\n- fixture\n",
            context.temp_dir.join("source-").simplified_display(),
        )
    );

    let output = context
        .tool_list()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success()
        .stderr("");
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert_eq!(
        report["tools"][0]["editable_project_location"]["path"],
        serde_json::to_value(PortablePathBuf::from(source.as_path()))?,
    );

    Ok(())
}

/// The receipt and the current editable installation can have independent protected declarations.
#[test]
fn tool_list_protected_editable_location() -> Result<()> {
    let context = tool_context();
    let script = indoc! {r#"
        [project.scripts]
        example = "example:main"
    "#};
    make_project(
        &context.temp_dir.join("previous-component"),
        "example",
        script,
    )?;
    make_project(
        &context.temp_dir.join("private-component"),
        "example",
        script,
    )?;
    context
        .tool_install()
        .args([
            "--editable",
            "--offline",
            "file:requested?key=/../previous-component",
        ])
        .env_remove(EnvVars::UV_NO_BUILD)
        .assert()
        .success();
    context
        .pip_install()
        .arg("--python")
        .arg(context.temp_dir.join("tools").join("example"))
        .args([
            "--offline",
            "--reinstall",
            "--editable",
            "file:visible${QUERY}",
        ])
        .env("QUERY", "?key=/../private-component")
        .env_remove(EnvVars::UV_NO_BUILD)
        .assert()
        .success();

    uv_snapshot!(context.filters(), context.tool_list(), @"
    exit_code: 0 (success)
    ----- stdout -----
    example v0.1.0 (editable from file://[TEMP_DIR]/visible)
    - example
    ");
    uv_snapshot!(context.filters(), context.tool_list().args([
        "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "outdated_only": false,
      "tools": [
        {
          "name": "example",
          "version": "0.1.0",
          "editable_project_location": {
            "url": "file://[TEMP_DIR]/visible"
          },
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/example",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/example/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "example",
              "path": "[TEMP_DIR]/bin/example"
            }
          ],
          "requirement": {
            "name": "example",
            "source": {
              "kind": "directory",
              "url": "file://[TEMP_DIR]/requested",
              "editable": true,
              "virtual": false
            }
          },
          "with": []
        }
      ],
      "skipped": []
    }
    "#);

    Ok(())
}

#[test]
fn tool_list_text_git_file_requirements() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(
        &context,
        "fixture",
        r#"[
            { name = "fixture", git = "file:///C:/repo%3Fkey=private.git", file-url = "file:///C:/repo" },
            { name = "extra", git = "file:///C:/other?rev=dev%3Fkey%3Dprivate.git", file-url = "file:///C:/other@dev" },
        ]"#,
    )?;
    write_distribution(&installed, "fixture", "1.0", None)?;
    uv_snapshot!(context.filters(), context.tool_list().args(["--show-version-specifiers", "--show-with"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    fixture v1.0 [required:  git+file://C:/repo] [with: extra @ git+file://C:/other@dev]
    - fixture
    "#);
    Ok(())
}

#[test]
fn tool_list_editable_reports_real_install() -> Result<()> {
    let context = tool_context();
    let project = context.temp_dir.join("source tree").join("é");
    make_project(
        &project,
        "editable_fixture",
        indoc! {r#"
            [project.scripts]
            editable-fixture = "editable_fixture:main"
        "#},
    )?;
    fs::write(
        project.join("src/editable_fixture/__init__.py"),
        "def main():\n    print('editable fixture')\n",
    )?;

    context
        .tool_install()
        .args(["--editable", "--offline"])
        .arg(&project)
        .env_remove(EnvVars::UV_NO_BUILD)
        .assert()
        .success();
    context
        .external_command(
            context
                .temp_dir
                .join("bin")
                .join(format!("editable-fixture{}", std::env::consts::EXE_SUFFIX)),
        )
        .assert()
        .success()
        .stdout(predicates::str::contains("editable fixture"));

    let site_packages = site_packages_path(
        &context.temp_dir.join("tools/editable-fixture"),
        "python3.12",
    );
    let direct_url: Value = serde_json::from_slice(&fs::read(
        site_packages.join("editable_fixture-0.1.0.dist-info/direct_url.json"),
    )?)?;
    assert_eq!(direct_url["dir_info"]["editable"], true);
    let installed_source = Url::parse(direct_url["url"].as_str().context("missing source URL")?)?
        .to_file_path()
        .map_err(|()| anyhow::anyhow!("installed source is not a local path"))?;
    assert_eq!(installed_source.simplified(), project.simplified());

    let output = uv_snapshot!(context.filters(), context.tool_list().args([
        "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "outdated_only": false,
      "tools": [
        {
          "name": "editable-fixture",
          "version": "0.1.0",
          "editable_project_location": {
            "path": "[TEMP_DIR]/source tree/é"
          },
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/editable-fixture",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/editable-fixture/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "editable-fixture",
              "path": "[TEMP_DIR]/bin/editable-fixture"
            }
          ],
          "requirement": {
            "name": "editable-fixture",
            "source": {
              "kind": "directory",
              "path": "[TEMP_DIR]/source tree/é",
              "editable": true,
              "virtual": false
            }
          },
          "with": []
        }
      ],
      "skipped": []
    }
    "#);
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        report["tools"][0]["editable_project_location"]["path"],
        serde_json::to_value(PortablePathBuf::from(installed_source.as_path()))?,
    );

    // Listing reports the recorded source even when the project has been moved.
    fs::rename(&project, context.temp_dir.join("moved-source"))?;
    assert!(!project.exists());
    let moved = context
        .tool_list()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success()
        .stderr("");
    assert_eq!(moved.get_output().stdout, output.stdout);

    Ok(())
}

/// An incomplete inventory keeps its readable tools alongside the skipped entries.
#[test]
fn tool_list_json_incomplete_inventory() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "working", r#"[{ name = "working" }]"#)?;
    write_distribution(&installed, "working", "1.0", None)?;
    create_tool(&context, "no-package", r#"[{ name = "no-package" }]"#)?;
    let root = context.temp_dir.join("tools");
    fs::create_dir(root.join("no-receipt"))?;
    fs::create_dir(root.join("bad-receipt"))?;
    fs::write(root.join("bad-receipt/uv-receipt.toml"), "[")?;

    uv_snapshot!(context.filters(), context.tool_list().args([
        "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "outdated_only": false,
      "tools": [
        {
          "name": "working",
          "version": "1.0",
          "latest_version": null,
          "environment": {
            "path": "[TEMP_DIR]/tools/working",
            "python": {
              "key": "cpython-3.12.[X]-[PLATFORM]",
              "path": "[TEMP_DIR]/tools/working/[BIN]/[PYTHON]",
              "version": "3.12.[X]",
              "implementation": "cpython"
            }
          },
          "commands": [
            {
              "name": "working",
              "path": "[TEMP_DIR]/bin/working"
            }
          ],
          "requirement": {
            "name": "working",
            "source": {
              "kind": "registry",
              "specifier": ""
            }
          },
          "with": []
        }
      ],
      "skipped": [
        {
          "name": "bad-receipt",
          "reason": "invalid-receipt"
        },
        {
          "name": "no-package",
          "reason": "missing-distribution"
        },
        {
          "name": "no-receipt",
          "reason": "missing-receipt"
        }
      ]
    }

    ----- stderr -----
    warning: Ignoring malformed tool `bad-receipt` (run `uv tool uninstall bad-receipt` to remove)
    Failed find package `no-package` in tool environment
    warning: Ignoring malformed tool `no-receipt` (run `uv tool uninstall no-receipt` to remove)
    "#);
    Ok(())
}

#[test]
fn tool_list_json_outdated_without_candidate() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;
    write_distribution(&installed, "fixture", "1.0", None)?;

    uv_snapshot!(context.filters(), context.tool_list().args([
        "--outdated", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "outdated_only": true,
      "tools": [],
      "skipped": [
        {
          "name": "fixture",
          "reason": "no-candidate"
        }
      ]
    }
    "#);
    Ok(())
}

#[test]
fn tool_list_jsonl() -> Result<()> {
    let context = tool_context();
    let installed = create_tool(&context, "fixture", r#"[{ name = "fixture" }]"#)?;
    write_distribution(
        &installed,
        "fixture",
        "1.0",
        Some(local_source(&context.temp_dir.join("source"), true)?),
    )?;

    uv_snapshot!(context.filters(), context.tool_list().args([
        "--output-format", "jsonl", "--preview-features", "jsonl",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"tool list","producer":{"version":"[VERSION]"},"outcome":"completed","exit_code":0,"data":{"schema":{"version":"preview"},"outdated_only":false,"tools":[{"name":"fixture","version":"1.0","editable_project_location":{"path":"[TEMP_DIR]/source"},"latest_version":null,"environment":{"path":"[TEMP_DIR]/tools/fixture","python":{"key":"cpython-3.12.[X]-[PLATFORM]","path":"[TEMP_DIR]/tools/fixture/[BIN]/[PYTHON]","version":"3.12.[X]","implementation":"cpython"}},"commands":[{"name":"fixture","path":"[TEMP_DIR]/bin/fixture"}],"requirement":{"name":"fixture","source":{"kind":"registry","specifier":""}},"with":[]}],"skipped":[]}}
    "#);
    Ok(())
}
