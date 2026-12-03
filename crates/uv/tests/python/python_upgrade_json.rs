use anyhow::{Context, Result};
use assert_cmd::assert::OutputAssertExt;
use assert_fs::prelude::*;
use serde_json::{Map, Value, json};

use uv_python_managed::downloads::ManagedPythonDownloadList;
use uv_python_types::PythonDownloadRequest;
use uv_static::EnvVars;
use uv_test::{TestContext, uv_snapshot};

const CPYTHON_RELEASES: &str =
    "https://github.com/astral-sh/python-build-standalone/releases/download";

struct PythonFixture {
    key: String,
    metadata: Value,
}

/// Select an exact native distribution from the embedded catalog.
fn python_fixture(context: &TestContext, version: &str) -> Result<PythonFixture> {
    let downloads = ManagedPythonDownloadList::new_only_embedded()?;
    let request = version.parse::<PythonDownloadRequest>()?.fill_platform()?;
    let download = downloads.find(&request)?;
    let url = download
        .download_urls(uv_python_types::PythonDownloadMirrors {
            cpython: Some(CPYTHON_RELEASES),
            ..Default::default()
        })?
        .into_iter()
        .next()
        .context("CPython fixture has no download URL")?;
    let catalog: Map<String, Value> = serde_json::from_slice(&fs_err::read(
        context
            .workspace_root
            .join("crates/uv-python-managed/download-metadata.json"),
    )?)?;
    let metadata = catalog
        .into_iter()
        .find_map(|(_, metadata)| {
            (metadata["url"].as_str() == Some(url.as_str())).then_some(metadata)
        })
        .context("CPython fixture is missing from the download metadata")?;
    Ok(PythonFixture {
        key: download.key().to_string(),
        metadata,
    })
}

fn write_catalog(context: &TestContext, fixtures: &[PythonFixture]) -> Result<()> {
    let catalog = fixtures
        .iter()
        .map(|fixture| (fixture.key.clone(), fixture.metadata.clone()))
        .collect::<Map<_, _>>();
    let path = context.temp_dir.child("python-downloads.json");
    path.write_str(&serde_json::to_string(&catalog)?)?;
    Ok(())
}

fn upgrade_context() -> TestContext {
    let context = uv_test::test_context_with_versions!(&[]);
    let catalog = context.temp_dir.join("python-downloads.json");
    context
        .with_env(EnvVars::UV_PYTHON_DOWNLOADS_JSON_URL, catalog)
        .with_env(EnvVars::UV_NO_CONFIG, "1")
        .with_managed_python_dirs()
        .with_filtered_python_keys()
        .with_filtered_exe_suffix()
        .with_filter((r#""os": "[^"]+""#, r#""os": "[OS]""#))
        .with_filter((r#""arch": "[^"]+""#, r#""arch": "[ARCH]""#))
        .with_filter((r#""libc": "[^"]+""#, r#""libc": "[LIBC]""#))
}

#[test]
fn python_upgrade_json_noop() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    let key = fixture.key.clone();
    write_catalog(&context, &[fixture])?;

    uv_snapshot!(context.filters(), context.python_upgrade().args(["--output-format", "json", "--preview-features", "json-output"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [],
      "errors": []
    }

    ----- stderr -----
    There are no installed versions to upgrade
    "#);

    uv_snapshot!(context.filters(), context.python_upgrade().args(["--output-format", "jsonl", "--preview-features", "jsonl"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"python upgrade","producer":{"version":"[VERSION]"},"outcome":"completed","exit_code":0,"data":{"schema":{"version":"preview"},"upgrades":[],"errors":[]}}

    ----- stderr -----
    There are no installed versions to upgrade
    "#);

    context.python_install().arg("3.12.9").assert().success();
    let output = uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "3.12",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "3.12",
          "outcome": "no-op",
          "from": [
            {
              "key": "cpython-3.12.9-[PLATFORM]",
              "version": "3.12.9",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 9
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
              "build": "20250317",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "build": "20250317"
          },
          "to": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "version": "3.12.9",
            "version_parts": {
              "major": 3,
              "minor": 12,
              "patch": 9
            },
            "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
            "build": "20250317",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": []
        }
      ],
      "errors": []
    }

    ----- stderr -----
    Python 3.12 is already on the latest supported patch release
    "#);
    let installed: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(installed["upgrades"][0]["from"][0]["key"], key);
    assert_eq!(
        installed["upgrades"][0]["from"][0],
        installed["upgrades"][0]["to"]
    );
    assert_eq!(
        installed["upgrades"][0]["to"]["version_parts"],
        json!({"major": 3, "minor": 12, "patch": 9})
    );
    Ok(())
}

#[test]
fn python_upgrade_json_patch_associates_retained_installations() -> Result<()> {
    let context = upgrade_context();
    let fixtures = [
        python_fixture(&context, "cpython-3.12.7")?,
        python_fixture(&context, "cpython-3.12.8")?,
        python_fixture(&context, "cpython-3.12.9")?,
    ];
    write_catalog(&context, &fixtures)?;
    context
        .python_install()
        .args(["3.12.7", "3.12.8"])
        .assert()
        .success();

    let output = uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "3.12",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "3.12",
          "outcome": "upgraded",
          "from": [
            {
              "key": "cpython-3.12.7-[PLATFORM]",
              "version": "3.12.7",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 7
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.7-[PLATFORM]",
              "build": "20241016",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            },
            {
              "key": "cpython-3.12.8-[PLATFORM]",
              "version": "3.12.8",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 8
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
              "build": "20250115",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "build": "20250317"
          },
          "to": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "version": "3.12.9",
            "version_parts": {
              "major": 3,
              "minor": 12,
              "patch": 9
            },
            "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
            "build": "20250317",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": [
            {
              "path": "[BIN]/python3.12",
              "from": {
                "key": "cpython-3.12.8-[PLATFORM]",
                "version": "3.12.8",
                "version_parts": {
                  "major": 3,
                  "minor": 12,
                  "patch": 8
                },
                "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
                "build": "20250115",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              },
              "to": {
                "key": "cpython-3.12.9-[PLATFORM]",
                "version": "3.12.9",
                "version_parts": {
                  "major": 3,
                  "minor": 12,
                  "patch": 9
                },
                "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
                "build": "20250317",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              }
            }
          ]
        }
      ],
      "errors": []
    }

    ----- stderr -----
    Installed Python 3.12.9 in [TIME]
     + cpython-3.12.9-[PLATFORM] (python3.12)
    "#);
    let upgraded: Value = serde_json::from_slice(&output.stdout)?;
    for fixture in &fixtures {
        assert!(
            context
                .temp_dir
                .child("managed")
                .child(&fixture.key)
                .is_dir()
        );
    }
    let executable = context
        .bin_dir
        .child(format!("python3.12{}", std::env::consts::EXE_SUFFIX));
    assert!(executable.is_file());
    assert_eq!(
        upgraded["upgrades"][0]["executables"][0]["path"],
        executable.path().to_string_lossy().replace('\\', "/")
    );
    assert_eq!(upgraded["upgrades"][0]["to"]["key"], fixtures[2].key);
    Ok(())
}

/// A bare upgrade derives separate download policies from stable and pre-release installations.
#[test]
fn python_upgrade_json_inferred_prerelease_policy() -> Result<()> {
    let context = upgrade_context();
    let stable = python_fixture(&context, "cpython-3.14.3")?;
    let upgrade = python_fixture(&context, "cpython-3.14.4")?;
    let candidate = python_fixture(&context, "cpython-3.14.5rc1")?;
    let key = upgrade.key.clone();
    let catalog = [stable, upgrade, candidate];
    write_catalog(&context, &catalog)?;
    context
        .python_install()
        .args(["3.14.3", "3.14.5rc1", "--no-bin"])
        .assert()
        .success();

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entries = report["upgrades"]
        .as_array()
        .context("missing upgrade entries")?;
    assert!(context.temp_dir.child("managed").child(&key).is_dir());
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["request"], entries[1]["request"]);
    assert_eq!(
        entries[0]["from"]
            .as_array()
            .context("missing previous installations")?
            .len(),
        1
    );
    assert_eq!(entries[0]["from"][0]["key"], catalog[0].key);
    assert_eq!(entries[0]["to"]["key"], key);
    assert_eq!(entries[0]["outcome"], "upgraded");
    assert_eq!(entries[1]["from"], json!([entries[1]["to"]]));
    assert_eq!(entries[1]["to"]["key"], catalog[2].key);
    assert_eq!(entries[1]["outcome"], "no-op");
    Ok(())
}

/// Both inferred policies select the installed stable patch when it is newer than the candidate.
#[test]
fn python_upgrade_json_inferred_requests_share_target() -> Result<()> {
    let context = upgrade_context();
    let candidate = python_fixture(&context, "cpython-3.14.0rc2")?;
    let stable = python_fixture(&context, "cpython-3.14.3")?;
    let catalog = [candidate, stable];
    write_catalog(&context, &catalog)?;
    context
        .python_install()
        .args(["3.14.0rc2", "3.14.3", "--no-bin"])
        .assert()
        .success();

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entries = report["upgrades"]
        .as_array()
        .context("missing upgrade entries")?;
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    let from = entry["from"]
        .as_array()
        .context("missing previous installations")?;
    assert_eq!(from.len(), 2);
    assert_eq!(from[0]["key"], catalog[0].key);
    assert_eq!(from[1]["key"], catalog[1].key);
    assert_eq!(entry["to"], from[1]);
    assert_eq!(entry["outcome"], "no-op");
    Ok(())
}

/// A minor version can select a pre-release when the catalog has no stable download.
#[test]
fn python_upgrade_json_prerelease_reinstall() -> Result<()> {
    let context = upgrade_context();
    let prerelease = python_fixture(&context, "cpython-3.14.0rc2")?;
    let key = prerelease.key.clone();
    write_catalog(&context, &[prerelease])?;
    context.python_install().arg("3.14").assert().success();

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "--reinstall",
            "3.14",
        ])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entry = &report["upgrades"][0];
    assert_eq!(entry["to"]["key"], key);
    assert_eq!(entry["from"], json!([entry["to"]]));
    assert_eq!(entry["outcome"], "reinstalled");
    Ok(())
}

#[test]
fn python_upgrade_json_same_key_build_replacement() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    let key = fixture.key.clone();
    let expected_build = fixture.metadata["build"]
        .as_str()
        .context("fixture has no build")?
        .to_owned();
    write_catalog(&context, &[fixture])?;
    context.python_install().arg("3.12.9").assert().success();
    let build = context.temp_dir.child("managed").child(&key).child("BUILD");
    build.write_str("19000101")?;

    let output = uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "3.12",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "3.12",
          "outcome": "upgraded",
          "from": [
            {
              "key": "cpython-3.12.9-[PLATFORM]",
              "version": "3.12.9",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 9
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
              "build": "19000101",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "build": "20250317"
          },
          "to": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "version": "3.12.9",
            "version_parts": {
              "major": 3,
              "minor": 12,
              "patch": 9
            },
            "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
            "build": "20250317",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": []
        }
      ],
      "errors": []
    }

    ----- stderr -----
    Installed Python 3.12.9 in [TIME]
     ~ cpython-3.12.9-[PLATFORM]
    "#);
    let upgraded: Value = serde_json::from_slice(&output.stdout)?;
    let entry = &upgraded["upgrades"][0];
    assert_eq!(entry["from"][0]["key"], key);
    assert_eq!(entry["to"]["key"], key);
    assert_eq!(entry["from"][0]["build"], "19000101");
    assert_eq!(entry["to"]["build"], expected_build);
    assert_eq!(fs_err::read_to_string(build.path())?, expected_build);
    Ok(())
}

/// A bare upgrade discovers its targets from managed installations before loading the catalog.
#[test]
fn python_upgrade_json_catalog_error() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    context
        .temp_dir
        .child("managed")
        .child(&fixture.key)
        .create_dir_all()?;
    context
        .temp_dir
        .child("python-downloads.json")
        .write_str("{")?;

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .code(2);
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entry = &report["upgrades"][0];
    assert_eq!(entry["outcome"], "not-completed");
    assert_eq!(entry["from"][0]["key"], fixture.key);
    assert_eq!(report["errors"], json!([{"kind": "operation"}]));
    Ok(())
}

/// A catalog error can precede download selection even after local installations are known.
#[test]
fn python_upgrade_json_explicit_catalog_error() -> Result<()> {
    let context = upgrade_context();
    let installed = python_fixture(&context, "cpython-3.14.0rc2")?;
    context
        .temp_dir
        .child("managed")
        .child(&installed.key)
        .create_dir_all()?;
    context
        .temp_dir
        .child("python-downloads.json")
        .write_str("{")?;

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "3.14",
            "pypy@3.14",
        ])
        .assert()
        .code(2);
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let requests = report["upgrades"].as_array().context("missing requests")?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["request"], "3.14");
    assert_eq!(requests[0]["from"][0]["key"], installed.key);
    assert_eq!(requests[1]["from"], json!([]));
    Ok(())
}

#[test]
fn python_upgrade_json_request_resolution_failure() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    write_catalog(&context, &[fixture])?;

    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "3.12", "9.99", "3.13",
    ]), @r#"
    exit_code: 2 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "3.12",
          "outcome": "not-completed",
          "from": [],
          "target": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "build": "20250317"
          },
          "to": null,
          "executables": []
        },
        {
          "request": "3.13",
          "outcome": "not-completed",
          "from": [],
          "target": null,
          "to": null,
          "executables": []
        },
        {
          "request": "9.99",
          "outcome": "failed",
          "from": [],
          "target": null,
          "to": null,
          "executables": [],
          "errors": [
            {
              "kind": "resolve"
            }
          ]
        }
      ],
      "errors": [
        {
          "kind": "operation"
        }
      ]
    }

    ----- stderr -----
    error: No download found for request: cpython-9.99-[PLATFORM]
    "#);
    Ok(())
}

#[test]
fn python_upgrade_jsonl_invalid_url_request() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    write_catalog(&context, &[fixture])?;

    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "jsonl", "--preview-features", "jsonl", "https:/secret:secret@example.org/request?token=secret#secret",
    ]), @r#"
    exit_code: 2 (failure)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"python upgrade","producer":{"version":"[VERSION]"},"outcome":"failed","exit_code":2,"error":{"kind":"invalid-request","message":"The request could not be satisfied"},"data":{"schema":{"version":"preview"},"upgrades":[{"request":"https://example.org/request","outcome":"failed","from":[],"target":null,"to":null,"executables":[],"errors":[{"kind":"resolve"}]}],"errors":[{"kind":"operation"}]}}

    ----- stderr -----
    error: `https://example.org/request` is not a valid Python download request; see `uv help python` for supported formats and `uv python list --only-downloads` for available versions
    "#);
    Ok(())
}

#[test]
fn python_upgrade_jsonl_downloads_disabled() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    write_catalog(&context, &[fixture])?;

    uv_snapshot!(context.filters(), context.python_upgrade()
        .args(["--output-format", "jsonl", "--preview-features", "jsonl", "3.12"])
        .env(EnvVars::UV_PYTHON_DOWNLOADS, "never"), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"python upgrade","producer":{"version":"[VERSION]"},"outcome":"failed","exit_code":1,"error":{"kind":"command-failed","message":"The command could not complete"},"data":{"schema":{"version":"preview"},"upgrades":[{"request":"3.12","outcome":"failed","from":[],"target":{"key":"cpython-3.12.9-[PLATFORM]","build":"20250317"},"to":null,"executables":[],"errors":[{"kind":"downloads-disabled"}]}],"errors":[]}}

    ----- stderr -----
    Python downloads are not allowed (`python-downloads = "never"`). Change to `python-downloads = "manual"` to allow explicit installs.
    "#);
    Ok(())
}

#[test]
fn python_upgrade_jsonl_invalid_patch_request() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    write_catalog(&context, &[fixture])?;

    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "jsonl", "--preview-features", "jsonl", "3.12.9", "3.12",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"python upgrade","producer":{"version":"[VERSION]"},"outcome":"failed","exit_code":1,"error":{"kind":"invalid-request","message":"The request could not be satisfied"},"data":{"schema":{"version":"preview"},"upgrades":[{"request":"3.12","outcome":"not-completed","from":[],"target":{"key":"cpython-3.12.9-[PLATFORM]","build":"20250317"},"to":null,"executables":[]},{"request":"3.12.9","outcome":"failed","from":[],"target":{"key":"cpython-3.12.9-[PLATFORM]","build":"20250317"},"to":null,"executables":[],"errors":[{"kind":"invalid-request"}]}],"errors":[{"kind":"operation"}]}}

    ----- stderr -----
    error: `uv python upgrade` only accepts minor versions, got: 3.12.9
    "#);
    Ok(())
}

#[test]
fn python_upgrade_json_partial_failure() -> Result<()> {
    let context = upgrade_context();
    let old = python_fixture(&context, "cpython-3.12.8")?;
    let new = python_fixture(&context, "cpython-3.12.9")?;
    let mut missing = python_fixture(&context, "cpython-3.13.1")?;
    // One request resolves to a URL without a supported archive extension.
    missing.metadata["url"] = json!("https://example.invalid/missing");
    missing.metadata["sha256"] = Value::Null;
    let missing_key = missing.key.clone();
    write_catalog(&context, &[old, new, missing])?;
    context.python_install().arg("3.12.8").assert().success();

    // Reverse the argument order to ensure completed results are sorted independently of the
    // download completion order. The failed download must not hide the successful patch upgrade.
    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "3.13", "3.12",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "3.12",
          "outcome": "upgraded",
          "from": [
            {
              "key": "cpython-3.12.8-[PLATFORM]",
              "version": "3.12.8",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 8
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
              "build": "20250115",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "build": "20250317"
          },
          "to": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "version": "3.12.9",
            "version_parts": {
              "major": 3,
              "minor": 12,
              "patch": 9
            },
            "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
            "build": "20250317",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": [
            {
              "path": "[BIN]/python3.12",
              "from": {
                "key": "cpython-3.12.8-[PLATFORM]",
                "version": "3.12.8",
                "version_parts": {
                  "major": 3,
                  "minor": 12,
                  "patch": 8
                },
                "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
                "build": "20250115",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              },
              "to": {
                "key": "cpython-3.12.9-[PLATFORM]",
                "version": "3.12.9",
                "version_parts": {
                  "major": 3,
                  "minor": 12,
                  "patch": 9
                },
                "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
                "build": "20250317",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              }
            }
          ]
        },
        {
          "request": "3.13",
          "outcome": "failed",
          "from": [],
          "target": {
            "key": "cpython-3.13.1-[PLATFORM]",
            "build": "20250115"
          },
          "to": null,
          "executables": [],
          "errors": [
            {
              "kind": "download"
            }
          ]
        }
      ],
      "errors": []
    }

    ----- stderr -----
    Installed Python 3.12.9 in [TIME]
     + cpython-3.12.9-[PLATFORM] (python3.12)
    error: Failed to install cpython-3.13.1-[PLATFORM]
      cause: Expected download URL (`https://example.invalid/missing`) to end in a supported file extension: `.tar.gz`, `.zip`, `.tar.bz2`, `.tar.lz`, `.tar.lzma`, `.tar.xz`, `.tar.zst`, `.tar`, `.tbz`, `.tgz`, `.tlz`, or `.txz`
    "#);
    assert!(
        !context
            .temp_dir
            .child("managed")
            .child(missing_key)
            .exists()
    );
    Ok(())
}

#[test]
fn python_upgrade_json_unmanaged_executable() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    write_catalog(&context, &[fixture])?;
    let executable = context
        .bin_dir
        .child(format!("python3.12{}", std::env::consts::EXE_SUFFIX));
    executable.write_str("unmanaged executable sentinel\n")?;

    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "3.12",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "3.12",
          "outcome": "installed",
          "from": [],
          "target": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "build": "20250317"
          },
          "to": {
            "key": "cpython-3.12.9-[PLATFORM]",
            "version": "3.12.9",
            "version_parts": {
              "major": 3,
              "minor": 12,
              "patch": 9
            },
            "path": "[TEMP_DIR]/managed/cpython-3.12.9-[PLATFORM]",
            "build": "20250317",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": []
        }
      ],
      "errors": []
    }

    ----- stderr -----
    warning: Executable already exists at `[BIN]/python3.12` but is not managed by uv; use `uv python install 3.12 --force` to replace it
    Installed Python 3.12.9 in [TIME]
     + cpython-3.12.9-[PLATFORM]
    "#);
    assert_eq!(
        fs_err::read_to_string(executable.path())?,
        "unmanaged executable sentinel\n"
    );
    Ok(())
}

#[test]
fn python_upgrade_json_quiet() -> Result<()> {
    let context = upgrade_context();
    write_catalog(&context, &[])?;
    uv_snapshot!(context.filters(), context.python_upgrade().args(["--output-format", "json", "--preview-features", "json-output", "-q"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [],
      "errors": []
    }
    "#);
    Ok(())
}

#[test]
fn python_upgrade_json_reinstall_any_reports_executed_keys() -> Result<()> {
    let context = upgrade_context();
    let first = python_fixture(&context, "cpython-3.12.8")?;
    let second = python_fixture(&context, "cpython-3.13.1")?;
    let newest = python_fixture(&context, "cpython-3.13.2")?;
    let newest_key = newest.key.clone();
    write_catalog(&context, &[first, second, newest])?;
    context
        .python_install()
        .args(["3.12.8", "3.13.1"])
        .assert()
        .success();

    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "--reinstall", "any",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "any",
          "outcome": "reinstalled",
          "from": [
            {
              "key": "cpython-3.12.8-[PLATFORM]",
              "version": "3.12.8",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 8
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
              "build": "20250115",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.12.8-[PLATFORM]",
            "build": "20250115"
          },
          "to": {
            "key": "cpython-3.12.8-[PLATFORM]",
            "version": "3.12.8",
            "version_parts": {
              "major": 3,
              "minor": 12,
              "patch": 8
            },
            "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
            "build": "20250115",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": [
            {
              "path": "[BIN]/python3.12",
              "from": {
                "key": "cpython-3.12.8-[PLATFORM]",
                "version": "3.12.8",
                "version_parts": {
                  "major": 3,
                  "minor": 12,
                  "patch": 8
                },
                "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
                "build": "20250115",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              },
              "to": {
                "key": "cpython-3.12.8-[PLATFORM]",
                "version": "3.12.8",
                "version_parts": {
                  "major": 3,
                  "minor": 12,
                  "patch": 8
                },
                "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
                "build": "20250115",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              }
            }
          ]
        },
        {
          "request": "any",
          "outcome": "reinstalled",
          "from": [
            {
              "key": "cpython-3.13.1-[PLATFORM]",
              "version": "3.13.1",
              "version_parts": {
                "major": 3,
                "minor": 13,
                "patch": 1
              },
              "path": "[TEMP_DIR]/managed/cpython-3.13.1-[PLATFORM]",
              "build": "20250115",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.13.1-[PLATFORM]",
            "build": "20250115"
          },
          "to": {
            "key": "cpython-3.13.1-[PLATFORM]",
            "version": "3.13.1",
            "version_parts": {
              "major": 3,
              "minor": 13,
              "patch": 1
            },
            "path": "[TEMP_DIR]/managed/cpython-3.13.1-[PLATFORM]",
            "build": "20250115",
            "os": "[OS]",
            "variant": "default",
            "implementation": "cpython",
            "arch": "[ARCH]",
            "libc": "[LIBC]"
          },
          "executables": [
            {
              "path": "[BIN]/python3.13",
              "from": {
                "key": "cpython-3.13.1-[PLATFORM]",
                "version": "3.13.1",
                "version_parts": {
                  "major": 3,
                  "minor": 13,
                  "patch": 1
                },
                "path": "[TEMP_DIR]/managed/cpython-3.13.1-[PLATFORM]",
                "build": "20250115",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              },
              "to": {
                "key": "cpython-3.13.1-[PLATFORM]",
                "version": "3.13.1",
                "version_parts": {
                  "major": 3,
                  "minor": 13,
                  "patch": 1
                },
                "path": "[TEMP_DIR]/managed/cpython-3.13.1-[PLATFORM]",
                "build": "20250115",
                "os": "[OS]",
                "variant": "default",
                "implementation": "cpython",
                "arch": "[ARCH]",
                "libc": "[LIBC]"
              }
            }
          ]
        }
      ],
      "errors": []
    }

    ----- stderr -----
    Installed 2 versions in [TIME]
     ~ cpython-3.12.8-[PLATFORM] (python3.12)
     ~ cpython-3.13.1-[PLATFORM] (python3.13)
    "#);
    assert!(!context.temp_dir.child("managed").child(newest_key).exists());
    Ok(())
}

#[test]
fn python_upgrade_json_reinstall_missing_download() -> Result<()> {
    let context = upgrade_context();
    let installed = python_fixture(&context, "cpython-3.12.8")?;
    write_catalog(&context, &[installed])?;
    context.python_install().arg("3.12.8").assert().success();

    // The catalog can resolve the original request but has dropped the exact installed key.
    let available = python_fixture(&context, "cpython-3.12.9")?;
    write_catalog(&context, &[available])?;

    uv_snapshot!(context.filters(), context.python_upgrade().args([
        "--output-format", "json", "--preview-features", "json-output", "--reinstall", "any",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "upgrades": [
        {
          "request": "any",
          "outcome": "failed",
          "from": [
            {
              "key": "cpython-3.12.8-[PLATFORM]",
              "version": "3.12.8",
              "version_parts": {
                "major": 3,
                "minor": 12,
                "patch": 8
              },
              "path": "[TEMP_DIR]/managed/cpython-3.12.8-[PLATFORM]",
              "build": "20250115",
              "os": "[OS]",
              "variant": "default",
              "implementation": "cpython",
              "arch": "[ARCH]",
              "libc": "[LIBC]"
            }
          ],
          "target": {
            "key": "cpython-3.12.8-[PLATFORM]",
            "build": null
          },
          "to": null,
          "executables": [],
          "errors": [
            {
              "kind": "resolve"
            }
          ]
        }
      ],
      "errors": []
    }

    ----- stderr -----
    warning: Failed to create reinstall request for existing installation `cpython-3.12.8-[PLATFORM]`: No download found for request: cpython-3.12.8-[PLATFORM]
    any Python is already on the latest supported patch release
    "#);
    Ok(())
}

#[test]
fn python_upgrade_json_reinstall_overlapping_requests() -> Result<()> {
    let context = upgrade_context();
    let old = python_fixture(&context, "cpython-3.12.8")?;
    let new = python_fixture(&context, "cpython-3.12.9")?;
    let old_key = old.key.clone();
    let new_key = new.key.clone();
    write_catalog(&context, &[old, new])?;
    context.python_install().arg("3.12.8").assert().success();

    // Any selects the installed exact key, while the explicit minor-version request selects
    // the newest patch. Sharing a matching version range does not give either request ownership
    // of the other request's operation.
    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "--reinstall",
            "any",
            "3.12",
        ])
        .assert()
        .code(0);
    let reinstalled: Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert_eq!(reinstalled["errors"], json!([]));
    let entries = reinstalled["upgrades"]
        .as_array()
        .context("missing upgrade entries")?;
    assert_eq!(entries.len(), 2);
    for (entry, request, outcome, key) in [
        (&entries[0], "3.12", "upgraded", &new_key),
        (&entries[1], "any", "reinstalled", &old_key),
    ] {
        assert_eq!(entry["request"], request);
        assert_eq!(entry["outcome"], outcome);
        assert_eq!(entry["to"]["key"], *key);
        let from = entry["from"]
            .as_array()
            .context("missing previous installations")?;
        assert_eq!(from.len(), 1);
        assert_eq!(from[0]["key"], old_key);
        for change in entry["executables"]
            .as_array()
            .context("missing executable changes")?
        {
            assert_eq!(change["to"]["key"], *key);
        }
    }
    assert!(context.temp_dir.child("managed").child(old_key).is_dir());
    assert!(context.temp_dir.child("managed").child(new_key).is_dir());
    Ok(())
}

#[test]
fn python_upgrade_json_finalization_failure() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    let key = fixture.key.clone();
    let next = python_fixture(&context, "cpython-3.13.2")?;
    let next_key = next.key.clone();
    write_catalog(&context, &[fixture, next])?;
    context
        .python_install()
        .args(["3.13.2", "--no-bin"])
        .assert()
        .success();
    context.python_install().arg("3.12.9").assert().success();
    let installation = context.temp_dir.child("managed").child(&key);
    let marker = installation.child(if cfg!(windows) {
        "Lib/EXTERNALLY-MANAGED"
    } else {
        "lib/python3.12/EXTERNALLY-MANAGED"
    });
    fs_err::remove_file(marker.path())?;
    fs_err::create_dir(marker.path())?;

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "3.12",
            "3.13",
        ])
        .assert()
        .code(2);
    let failed: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entry = &failed["upgrades"][0];
    assert_eq!(entry["outcome"], "failed");
    assert_eq!(entry["errors"], json!([{"kind": "finalize"}]));
    assert_eq!(entry["request"], "3.12");
    assert_eq!(entry["from"][0]["key"], key);
    assert_eq!(entry["to"]["key"], key);
    assert_eq!(entry["executables"], json!([]));
    assert_eq!(failed["errors"][0]["kind"], "operation");
    assert!(installation.is_dir());
    let skipped = &failed["upgrades"][1];
    assert_eq!(skipped["request"], "3.13");
    assert_eq!(skipped["outcome"], "not-completed");
    assert_eq!(skipped["from"][0]["key"], next_key);
    assert_eq!(skipped["to"]["key"], next_key);
    Ok(())
}

/// A reinstall restores the interpreter before replacing its dangling executable link.
#[test]
fn python_upgrade_json_repairs_missing_executable() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    let installation = context.temp_dir.child("managed").child(&fixture.key);
    write_catalog(&context, &[fixture])?;
    context.python_install().arg("3.12.9").assert().success();

    let interpreter = installation.child(if cfg!(windows) {
        "python.exe"
    } else {
        "bin/python3.12"
    });
    fs_err::remove_file(interpreter.path())?;
    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "--reinstall",
            "3.12",
        ])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert!(interpreter.is_file());
    let entry = &report["upgrades"][0];
    assert_eq!(entry["from"], json!([entry["to"]]));
    let changes = entry["executables"]
        .as_array()
        .context("missing executable changes")?;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].get("from"), Some(&Value::Null));
    assert_eq!(changes[0]["to"], entry["to"]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn python_upgrade_json_launcher_reaches_failed_reinstall() -> Result<()> {
    let context = upgrade_context();
    let mut fixtures = [
        python_fixture(&context, "cpython-3.12.8")?,
        python_fixture(&context, "cpython-3.12.9")?,
    ];
    write_catalog(&context, &fixtures)?;
    context
        .python_install()
        .args(["3.12.8", "3.12.9"])
        .assert()
        .success();

    // Reinstalling 3.12.8 replaces its direct launcher with the shared minor-version
    // link, which points to 3.12.9 even when that reinstall fails.
    let executable = context.bin_dir.child("python3.12");
    let destination = fs_err::canonicalize(executable.path())?;
    let old = context
        .temp_dir
        .child("managed")
        .child(&fixtures[0].key)
        .child("bin/python3.12");
    fs_err::remove_file(executable.path())?;
    fs_err::os::unix::fs::symlink(old.path(), executable.path())?;
    fixtures[1].metadata["url"] = json!("https://example.invalid/missing");
    fixtures[1].metadata["sha256"] = Value::Null;
    write_catalog(&context, &fixtures)?;

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "--reinstall",
            "any",
            "3.12",
        ])
        .assert()
        .code(1);
    assert_eq!(fs_err::canonicalize(executable.path())?, destination);
    let result: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entries = result["upgrades"].as_array().context("missing upgrades")?;
    assert_eq!(entries.len(), 3);
    for entry in entries {
        if entry["target"]["key"] == fixtures[1].key {
            assert_eq!(entry["outcome"], "failed");
            assert_eq!(entry["executables"][0]["from"]["key"], fixtures[0].key);
            assert_eq!(entry["executables"][0]["to"]["key"], fixtures[1].key);
        } else {
            assert_eq!(entry["outcome"], "reinstalled");
            assert_eq!(entry["executables"], json!([]));
        }
    }
    Ok(())
}

/// A minor-version link can reference a newer installation than the stable upgrade target.
#[cfg(unix)]
#[test]
fn python_upgrade_json_repairs_link_to_unselected_prerelease() -> Result<()> {
    let context = upgrade_context();
    let fixtures = [
        python_fixture(&context, "cpython-3.14.4")?,
        python_fixture(&context, "cpython-3.14.5rc1")?,
    ];
    write_catalog(&context, &fixtures)?;
    context.python_install().arg("3.14").assert().success();
    context
        .python_install()
        .args(["3.14.5rc1", "--no-bin"])
        .assert()
        .success();

    let managed = context.temp_dir.child("managed");
    let minor_link = managed.child(fixtures[0].key.replace("3.14.4", "3.14"));
    fs_err::remove_file(minor_link.path())?;
    let executable = context.bin_dir.child("python3.14");
    assert!(!executable.path().try_exists()?);

    let output = context
        .python_upgrade()
        .args([
            "3.14",
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success();
    assert!(
        fs_err::canonicalize(executable.path())?.starts_with(fs_err::canonicalize(
            managed.child(&fixtures[1].key).path()
        )?)
    );
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entry = &report["upgrades"][0];
    assert_eq!(entry["to"]["key"], fixtures[0].key);
    assert_eq!(entry["outcome"], "updated-executables");
    let change = &entry["executables"][0];
    assert!(
        change["path"]
            .as_str()
            .context("missing path")?
            .ends_with("/python3.14")
    );
    assert_eq!(change.get("from"), Some(&Value::Null));
    assert_eq!(change["to"]["key"], fixtures[1].key);
    Ok(())
}

/// Finalizing the minor-version links can also repair a launcher for another installed minor.
#[cfg(unix)]
#[test]
fn python_upgrade_json_repairs_another_minor_version_link() -> Result<()> {
    let context = upgrade_context();
    let fixtures = [
        python_fixture(&context, "cpython-3.12.9")?,
        python_fixture(&context, "cpython-3.13.2")?,
    ];
    write_catalog(&context, &fixtures)?;
    context
        .python_install()
        .args(["3.12", "3.13"])
        .assert()
        .success();
    let managed = context.temp_dir.child("managed");
    let minor_link = managed.child(fixtures[1].key.replace("3.13.2", "3.13"));
    fs_err::remove_file(minor_link.path())?;
    let executable = context.bin_dir.child("python3.13");
    assert!(!executable.path().try_exists()?);

    let output = context
        .python_upgrade()
        .arg("3.12")
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success();
    assert!(executable.path().try_exists()?);
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert_eq!(report["upgrades"][0]["outcome"], "no-op");
    let change = &report["additional_executables"][0];
    assert!(
        change["path"]
            .as_str()
            .context("missing path")?
            .ends_with("/python3.13")
    );
    assert_eq!(change.get("from"), Some(&Value::Null));
    assert_eq!(change["to"]["key"], fixtures[1].key);
    Ok(())
}

/// Launchers created by `--default` can follow a minor-version link during an upgrade.
#[test]
fn python_upgrade_json_updates_default_aliases() -> Result<()> {
    let context = upgrade_context();
    let storage = context.temp_dir.child("storage");
    storage.create_dir_all()?;
    let managed = context.temp_dir.child("linked-installations");
    uv_fs::create_symlink(storage.path(), managed.path())?;
    let context = context.with_env(EnvVars::UV_PYTHON_INSTALL_DIR, managed.path());
    let fixtures = [
        python_fixture(&context, "cpython-3.12.8")?,
        python_fixture(&context, "cpython-3.12.9")?,
    ];
    write_catalog(&context, &fixtures)?;
    context
        .python_install()
        .args(["3.12.8", "--default"])
        .assert()
        .success();

    let output = context
        .python_upgrade()
        .args([
            "3.12",
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
        ])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let changes = report["upgrades"][0]["executables"]
        .as_array()
        .context("missing executable changes")?;
    let mut aliases = vec![];
    for change in changes {
        let path = std::path::Path::new(change["path"].as_str().context("missing path")?);
        let name = path
            .file_name()
            .context("missing launcher name")?
            .to_str()
            .context("invalid launcher name")?;
        aliases.push(
            name.strip_suffix(std::env::consts::EXE_SUFFIX)
                .unwrap_or(name),
        );
        assert_eq!(change["from"]["key"], fixtures[0].key);
        assert_eq!(change["to"]["key"], fixtures[1].key);
    }
    aliases.sort_unstable();
    assert_eq!(aliases, ["python", "python3", "python3.12"]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn python_upgrade_json_records_unresolved_executable_after_finalization_failure() -> Result<()> {
    let context = upgrade_context();
    let fixtures = [
        python_fixture(&context, "cpython-3.12.8")?,
        python_fixture(&context, "cpython-3.12.9")?,
        python_fixture(&context, "cpython-3.13.2")?,
    ];
    write_catalog(&context, &fixtures)?;
    context
        .python_install()
        .args(["3.12.8", "3.13.2"])
        .assert()
        .success();

    // Point the executable at the patch installation, without a minor-version link.
    let managed = context.temp_dir.child("managed");
    let executable = context.bin_dir.child("python3.12");
    let original = fs_err::canonicalize(executable.path())?;
    fs_err::remove_file(executable.path())?;
    fs_err::os::unix::fs::symlink(original, executable.path())?;
    let minor_link = managed.child(fixtures[0].key.replace("3.12.8", "3.12"));
    if minor_link.path().is_symlink() {
        fs_err::remove_file(minor_link.path())?;
    }
    // The 3.12 executable is updated before 3.13 finalization, then the
    // failed finalization stops creation of the minor-version link.
    let marker = managed
        .child(&fixtures[2].key)
        .child("lib/python3.13/EXTERNALLY-MANAGED");
    fs_err::remove_file(marker.path())?;
    fs_err::create_dir(marker.path())?;
    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "3.12",
            "3.13",
        ])
        .assert()
        .code(2);
    let failed: Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert!(executable.path().is_symlink());
    assert!(!executable.path().try_exists()?);
    let entry = failed["upgrades"]
        .as_array()
        .context("missing upgrade entries")?
        .iter()
        .find(|entry| entry["request"] == "3.12")
        .context("missing 3.12 upgrade")?;
    assert_eq!(entry["outcome"], "not-completed");
    assert_eq!(entry["to"]["key"], fixtures[1].key);
    let change = &entry["executables"][0];
    assert_eq!(
        change["path"],
        executable
            .path()
            .to_str()
            .context("invalid executable path")?
    );
    assert_eq!(change["from"]["key"], fixtures[0].key);
    assert_eq!(change.get("to"), Some(&Value::Null));

    // The selected patch is already installed. Retrying its upgrade repairs the
    // executable through the minor version link, without writing the launcher.
    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "3.12",
        ])
        .assert()
        .success();
    assert!(executable.path().try_exists()?);
    let retry: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entry = &retry["upgrades"][0];
    assert_eq!(entry["outcome"], "updated-executables");
    let repair = &entry["executables"][0];
    assert_eq!(repair["path"], change["path"]);
    assert_eq!(repair.get("from"), Some(&Value::Null));
    assert_eq!(repair["to"]["key"], fixtures[1].key);
    Ok(())
}

#[test]
fn python_upgrade_json_bytecode_failure() -> Result<()> {
    let context = upgrade_context();
    let fixture = python_fixture(&context, "cpython-3.12.9")?;
    let key = fixture.key.clone();
    let next = python_fixture(&context, "cpython-3.13.2")?;
    let next_key = next.key.clone();
    write_catalog(&context, &[fixture, next])?;
    context
        .python_install()
        .args(["3.13.2", "--no-bin"])
        .assert()
        .success();
    context.python_install().arg("3.12.9").assert().success();
    let installation = context.temp_dir.child("managed").child(&key);
    let executable = installation.child(if cfg!(windows) {
        "python.exe"
    } else {
        "bin/python3.12"
    });
    executable.write_str("not a Python interpreter\n")?;

    let output = context
        .python_upgrade()
        .args([
            "--output-format",
            "json",
            "--preview-features",
            "json-output",
            "3.12",
            "3.13",
            "--compile-bytecode",
        ])
        .assert()
        .code(2);
    let failed: Value = serde_json::from_slice(&output.get_output().stdout)?;
    let entry = &failed["upgrades"][0];
    assert_eq!(entry["outcome"], "failed");
    assert_eq!(entry["errors"], json!([{"kind": "bytecode"}]));
    assert_eq!(entry["request"], "3.12");
    assert_eq!(entry["from"][0]["key"], key);
    assert_eq!(entry["to"]["key"], key);
    assert_eq!(entry["executables"], json!([]));
    assert_eq!(failed["errors"][0]["kind"], "bytecode");
    let skipped = &failed["upgrades"][1];
    assert_eq!(skipped["request"], "3.13");
    assert_eq!(skipped["outcome"], "not-completed");
    assert_eq!(skipped["from"][0]["key"], next_key);
    assert_eq!(skipped["to"]["key"], next_key);
    Ok(())
}
