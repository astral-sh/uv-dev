use anyhow::Result;
use assert_cmd::assert::OutputAssertExt;
use assert_fs::prelude::*;
use indoc::{formatdoc, indoc};
use serde_json::Value;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

use uv_static::EnvVars;
#[cfg(unix)]
use uv_test::ReadOnlyDirectoryGuard;
use uv_test::packse::PackseServer;
use uv_test::uv_snapshot;

/// A discarded lock still counts as an update, including when planning the write.
#[test]
fn lock_json_replaces_unusable_lockfile() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    context
        .temp_dir
        .child("pyproject.toml")
        .write_str(indoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"
    "#})?;
    let lock = context.temp_dir.child("uv.lock");
    let unusable = indoc! {r#"
        version = 1
        requires-python = ">=3.12"

        [[package]]
        name = "project"
        version = "0.1.0"
        source = { registry = "https://[invalid/simple" }
    "#};
    lock.write_str(unusable)?;

    uv_snapshot!(context.filters(), context.lock()
        .env_remove(EnvVars::UV_EXCLUDE_NEWER)
        .args(["--output-format", "json", "--dry-run"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "unusable-lockfile"
        }
      },
      "action": "update",
      "dry_run": true
    }

    ----- stderr -----
    warning: The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features json-output` to disable this warning.
    warning: Failed to validate existing lockfile
      cause: Could not parse absolute URL `https://[invalid/simple` as a valid URL
      cause: invalid IPv6 address
    Resolved 1 package in [TIME]
    Add project v0.1.0
    "#);
    assert_eq!(fs_err::read_to_string(&lock)?, unusable);

    uv_snapshot!(context.filters(), context.lock()
        .env_remove(EnvVars::UV_EXCLUDE_NEWER)
        .args(["--dry-run", "--no-progress", "--output-format", "jsonl", "--preview-features", "jsonl"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"lock","producer":{"version":"[VERSION]"},"outcome":"completed","exit_code":0,"data":{"schema":{"version":"preview"},"path":"[TEMP_DIR]/uv.lock","status":{"kind":"stale","reason":{"kind":"unusable-lockfile"}},"action":"update","dry_run":true}}

    ----- stderr -----
    warning: Failed to validate existing lockfile
      cause: Could not parse absolute URL `https://[invalid/simple` as a valid URL
      cause: invalid IPv6 address
    Resolved 1 package in [TIME]
    Add project v0.1.0
    "#);
    assert_eq!(fs_err::read_to_string(&lock)?, unusable);

    uv_snapshot!(context.filters(), context.lock()
        .env_remove(EnvVars::UV_EXCLUDE_NEWER)
        .args(["--output-format", "json"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "fresh"
      },
      "previous_status": {
        "kind": "stale",
        "reason": {
          "kind": "unusable-lockfile"
        }
      },
      "action": "update",
      "dry_run": false
    }

    ----- stderr -----
    warning: The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features json-output` to disable this warning.
    warning: Failed to validate existing lockfile
      cause: Could not parse absolute URL `https://[invalid/simple` as a valid URL
      cause: invalid IPv6 address
    Resolved 1 package in [TIME]
    "#);
    assert_ne!(fs_err::read_to_string(&lock)?, unusable);
    Ok(())
}

#[test]
fn lock_check_json_freshness() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let manifest = context.temp_dir.child("pyproject.toml");
    manifest.write_str(indoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"
    "#})?;

    let output = uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "missing-lockfile"
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    error: Unable to find lockfile at `uv.lock`, but `--check` was provided.

    hint: To create the lockfile, run `uv lock --project [TEMP_DIR]/` with the same global and resolution options.
    "#);
    serde_json::from_slice::<Value>(&output.stdout)?;
    assert!(!context.temp_dir.child("uv.lock").exists());

    context.lock().arg("--offline").assert().success();
    let lock = context.read("uv.lock");
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "fresh"
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    "#);

    manifest.write_str(&context.read("pyproject.toml").replace("0.1.0", "0.2.0"))?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "version-changed",
          "package": "project",
          "expected": "0.2.0",
          "actual": "0.1.0"
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: Package `project` has version `0.2.0`, but the lockfile records `0.1.0`

    hint: To update the lockfile, run `uv lock`.
    "#);
    assert_eq!(context.read("uv.lock"), lock);

    // An ordinary JSON lock updates the file instead of implicitly checking it.
    uv_snapshot!(context.filters(), context.lock().args([
        "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "fresh"
      },
      "previous_status": {
        "kind": "stale",
        "reason": {
          "kind": "version-changed",
          "package": "project",
          "expected": "0.2.0",
          "actual": "0.1.0"
        }
      },
      "action": "update",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    Updated project v0.1.0 -> v0.2.0
    "#);
    assert_ne!(context.read("uv.lock"), lock);
    context
        .lock()
        .args(["--check", "--offline"])
        .assert()
        .success();
    Ok(())
}

#[test]
fn lock_json_actions() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let manifest = context.temp_dir.child("pyproject.toml");
    manifest.write_str(indoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"
    "#})?;

    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "jsonl", "--preview-features", "jsonl", "--offline",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {"type":"result","protocol_version":1,"command":"lock","producer":{"version":"[VERSION]"},"outcome":"completed","exit_code":1,"data":{"schema":{"version":"preview"},"path":"[TEMP_DIR]/uv.lock","status":{"kind":"stale","reason":{"kind":"missing-lockfile"}},"action":"check","dry_run":false}}

    ----- stderr -----
    error: Unable to find lockfile at `uv.lock`, but `--check` was provided.

    hint: To create the lockfile, run `uv lock --project [TEMP_DIR]/` with the same global and resolution options.
    "#);
    assert!(!context.temp_dir.child("uv.lock").exists());

    uv_snapshot!(context.filters(), context.lock().args([
        "--dry-run", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "missing-lockfile"
        }
      },
      "action": "create",
      "dry_run": true
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    Add project v0.1.0
    "#);
    assert!(!context.temp_dir.child("uv.lock").exists());

    uv_snapshot!(context.filters(), context.lock().args([
        "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "fresh"
      },
      "previous_status": {
        "kind": "stale",
        "reason": {
          "kind": "missing-lockfile"
        }
      },
      "action": "create",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    "#);
    let lock = context.read("uv.lock");
    uv_snapshot!(context.filters(), context.lock().args([
        "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "fresh"
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    "#);
    assert_eq!(context.read("uv.lock"), lock);

    uv_snapshot!(context.filters(), context.lock().args([
        "--dry-run", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "fresh"
      },
      "action": "check",
      "dry_run": true
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    No lockfile changes detected
    "#);
    assert_eq!(context.read("uv.lock"), lock);

    manifest.write_str(&context.read("pyproject.toml").replace("0.1.0", "0.2.0"))?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--dry-run", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "version-changed",
          "package": "project",
          "expected": "0.2.0",
          "actual": "0.1.0"
        }
      },
      "action": "update",
      "dry_run": true
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    Update project v0.1.0 -> v0.2.0
    "#);
    assert_eq!(context.read("uv.lock"), lock);

    // Existence-only checks must not claim that the stale lock is fresh.
    uv_snapshot!(context.filters(), context.lock().args([
        "--check-exists", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "not-checked"
      },
      "action": "use",
      "dry_run": false
    }

    ----- stderr -----
    warning: The lockfile at `uv.lock` was only checked for validity, not whether it is up-to-date, because `--check-exists` was provided; use `--check` instead
    "#);
    assert_eq!(context.read("uv.lock"), lock);

    manifest.write_str(
        &context
            .read("pyproject.toml")
            .replace("name = \"project\"", "name = \"renamed\""),
    )?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check-exists", "--output-format", "json", "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "missing-root",
          "package": "renamed"
        }
      },
      "action": "use",
      "dry_run": false
    }

    ----- stderr -----
    error: The lockfile at `uv.lock` needs to be updated, but `--check-exists` was provided.
      cause: Workspace member `renamed` is missing from the lockfile

    hint: To update the lockfile, run `uv lock`.
    "#);
    assert_eq!(context.read("uv.lock"), lock);
    Ok(())
}

/// Removing an extra's index scope changes the source even when the marker and index are unchanged.
#[test]
fn lock_json_registry_scope_change() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let index = context.temp_dir.child("index");
    index.create_dir_all()?;
    let wheel = "ok-1.0.0-py3-none-any.whl";
    fs_err::copy(
        context.workspace_root.join("test/links").join(wheel),
        index.child(wheel),
    )?;
    let manifest = context.temp_dir.child("pyproject.toml");
    let project = indoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"

        [project.optional-dependencies]
        legacy = ["ok"]

        [tool.uv.sources]
        ok = { index = "local", extra = "legacy" }

        [[tool.uv.index]]
        name = "local"
        format = "flat"
        url = "./index"
        explicit = true
    "#};
    manifest.write_str(project)?;
    context.lock().arg("--offline").assert().success();

    manifest.write_str(&project.replace(r#", extra = "legacy""#, ""))?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "package-requirements-changed",
          "package": "project",
          "expected": [
            {
              "name": "ok",
              "marker": "extra == 'legacy'",
              "source": {
                "kind": "registry",
                "specifier": "",
                "index": "file://[TEMP_DIR]/index"
              }
            }
          ],
          "actual": [
            {
              "name": "ok",
              "marker": "extra == 'legacy'",
              "source": {
                "kind": "registry",
                "specifier": "",
                "index": "file://[TEMP_DIR]/index",
                "scope": {
                  "package": "project",
                  "extra": "legacy"
                }
              }
            }
          ]
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 2 packages in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: Requirements for `project==0.1.0` changed from `ok (index: file://[TEMP_DIR]/index) (for project[legacy]) ; extra == 'legacy'` to `ok (index: file://[TEMP_DIR]/index) ; extra == 'legacy'`

    hint: To update the lockfile, run `uv lock`.
    "#);

    Ok(())
}

#[test]
fn lock_check_json_cutoff() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    context
        .temp_dir
        .child("pyproject.toml")
        .write_str(indoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"
    "#})?;
    context.lock().arg("--offline").assert().success();
    let lock = context.read("uv.lock");
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "json", "--preview-features", "json-output",
        "--exclude-newer", "2024-01-01T00:00:00Z", "--offline",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "exclude-newer-changed",
          "expected": "2024-01-01T00:00:00Z",
          "actual": "2024-03-25T00:00:00Z"
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolving despite existing lockfile: `exclude-newer` timestamp changed from `2024-03-25T00:00:00Z` to `2024-01-01T00:00:00Z`
    Resolved 1 package in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: `exclude-newer` timestamp changed from `2024-03-25T00:00:00Z` to `2024-01-01T00:00:00Z`

    hint: To update the lockfile, run `uv lock`.
    "#);
    assert_eq!(context.read("uv.lock"), lock);
    Ok(())
}

#[test]
fn lock_check_json_offline_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = PackseServer::new("simple/single-package.toml");
    context
        .temp_dir
        .child("pyproject.toml")
        .write_str(&formatdoc! {r#"
        [project]
        name = "workspace-demo"
        version = "0.1.0"
        requires-python = ">=3.12"
        dependencies = ["a @ {wheel_url}"]

        [tool.uv.workspace]
        members = ["member-demo"]
    "#, wheel_url = server.file_url("a-1.0.0-py3-none-any.whl")})?;
    let member = context.temp_dir.child("member-demo/pyproject.toml");
    member.write_str(indoc! {r#"
        [project]
        name = "member-demo"
        version = "0.1.0"
        dependencies = ["a>=0.1.0"]
    "#})?;
    context.lock().assert().success();
    let lock = context.read("uv.lock");

    // A requested upgrade is not evidence that the existing lock is stale.
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "json", "--preview-features", "json-output",
        "--upgrade-package", "a", "--offline", "--no-cache",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "indeterminate"
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    error: Failed to download `a @ http://[LOCALHOST]/files/a-1.0.0-py3-none-any.whl`
      cause: Network connectivity is disabled, but the requested data wasn't found in the cache: http://[LOCALHOST]/files/a-1.0.0-py3-none-any.whl
    "#);

    // A subsequent metadata failure must not erase a proven requirement mismatch.
    member.write_str(&fs_err::read_to_string(&member)?.replace(">=0.1.0", ">=1.0.0"))?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--output-format", "json", "--preview-features", "json-output",
        "--offline", "--no-cache",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "package-requirements-changed",
          "package": "member-demo",
          "expected": [
            {
              "name": "a",
              "source": {
                "kind": "registry",
                "specifier": ">=1"
              }
            }
          ],
          "actual": [
            {
              "name": "a",
              "source": {
                "kind": "registry",
                "specifier": ">=0.1"
              }
            }
          ]
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    error: Failed to download `a @ http://[LOCALHOST]/files/a-1.0.0-py3-none-any.whl`
      cause: Network connectivity is disabled, but the requested data wasn't found in the cache: http://[LOCALHOST]/files/a-1.0.0-py3-none-any.whl
    "#);
    assert_eq!(context.read("uv.lock"), lock);

    // The lockfile is still stale after a failed update.
    uv_snapshot!(context.filters(), context.lock().args([
        "--output-format", "json", "--preview-features", "json-output", "--offline", "--no-cache",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "package-requirements-changed",
          "package": "member-demo",
          "expected": [
            {
              "name": "a",
              "source": {
                "kind": "registry",
                "specifier": ">=1"
              }
            }
          ],
          "actual": [
            {
              "name": "a",
              "source": {
                "kind": "registry",
                "specifier": ">=0.1"
              }
            }
          ]
        }
      },
      "dry_run": false
    }

    ----- stderr -----
    error: Failed to download `a @ http://[LOCALHOST]/files/a-1.0.0-py3-none-any.whl`
      cause: Network connectivity is disabled, but the requested data wasn't found in the cache: http://[LOCALHOST]/files/a-1.0.0-py3-none-any.whl
    "#);
    assert_eq!(context.read("uv.lock"), lock);
    Ok(())
}

#[tokio::test]
async fn lock_json_failed_create() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let unauthorized = MockServer::start().await;
    Mock::given(path("/a-1.0.0-py3-none-any.whl"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&unauthorized)
        .await;
    context
        .temp_dir
        .child("pyproject.toml")
        .write_str(&formatdoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"
        dependencies = ["a @ {wheel_url}"]
    "#, wheel_url = format!("{}/a-1.0.0-py3-none-any.whl", unauthorized.uri())})?;

    uv_snapshot!(context.filters(), context.lock().args([
        "--output-format", "json", "--preview-features", "json-output", "--no-cache",
    ]), @r#"
    exit_code: 2 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "missing-lockfile"
        }
      },
      "dry_run": false
    }

    ----- stderr -----
    error: Failed to download `a @ http://[LOCALHOST]/a-1.0.0-py3-none-any.whl`
      cause: Failed to fetch: http://[LOCALHOST]/a-1.0.0-py3-none-any.whl
      cause: HTTP status client error (401 Unauthorized) for url (http://[LOCALHOST]/a-1.0.0-py3-none-any.whl)
    "#);
    assert!(!context.temp_dir.child("uv.lock").exists());
    Ok(())
}

/// A lock rebuilt from cached backend metadata has the same file URL in its differences.
#[test]
fn lock_json_cached_file_url() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    uv_test::make_project(
        &context.temp_dir,
        "parent",
        indoc! {r#"
        dependencies = ["provider"]

        [tool.uv.sources]
        provider = { path = "provider" }
    "#},
    )?;
    let provider = context.temp_dir.child("provider");
    provider.child("pyproject.toml").write_str(indoc! {r#"
        [project]
        name = "provider"
        version = "0.1.0"
        requires-python = ">=3.11,<3.13"
        dynamic = ["dependencies"]

        [build-system]
        requires = []
        backend-path = ["."]
        build-backend = "backend"
    "#})?;
    provider.child("backend.py").write_str(indoc! {r#"
        import os
        from pathlib import Path

        def prepare_metadata_for_build_wheel(metadata_directory, config_settings=None):
            info = Path(metadata_directory, "provider-0.1.0.dist-info")
            info.mkdir()
            (info / "METADATA").write_text(
                "Metadata-Version: 2.3\n"
                "Name: provider\n"
                "Version: 0.1.0\n"
                f"Requires-Dist: dep @ {os.environ['DECLARATION']}\n"
            )
            return info.name
    "#})?;
    let url = uv_redacted::SafeUrl::from_file_path(context.temp_dir.join("visible")).unwrap();
    uv_test::make_project(&context.temp_dir.join("private-value"), "dep", "")?;
    context
        .lock()
        .arg("--offline")
        .env("DECLARATION", format!("{url}${{QUERY}}"))
        .env("QUERY", "?key=/../private-value")
        .assert()
        .success();

    // The backend requires `DECLARATION`, so the second invocation must reuse its cached metadata.
    fs_err::remove_file(context.temp_dir.join("uv.lock"))?;
    context
        .lock()
        .arg("--offline")
        .env_remove("DECLARATION")
        .assert()
        .success();

    uv_test::make_project(&provider, "provider", "")?;
    uv_snapshot!(context.filters(), context.lock()
        .args(["--offline", "--check", "--output-format", "json", "--preview-features", "json-output"]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "package-requirements-changed",
          "package": "provider",
          "expected": [],
          "actual": [
            {
              "name": "dep",
              "source": {
                "kind": "directory",
                "url": "file://[TEMP_DIR]/visible",
                "editable": false,
                "virtual": false
              }
            }
          ]
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 2 packages in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: Requirements for `provider==0.1.0` differ; removed: dep @ file://[TEMP_DIR]/visible

    hint: To update the lockfile, run `uv lock`.
    "#);
    Ok(())
}

#[test]
fn lock_json_distinguishes_file_queries_from_file_names() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let project = context.temp_dir.child("pyproject.toml");
    let declaration = indoc! {r#"
        [project]
        name = "parent"
        version = "0.1.0"
        requires-python = ">=3.12"
    "#};
    let dir = uv_redacted::SafeUrl::from_directory_path(context.temp_dir.path()).unwrap();
    project.write_str(&formatdoc! {r#"
        {declaration}
        [tool.uv]
        build-constraint-dependencies = [
            "dir @ {dir}pkg%3Fname?key=private-value",
            "git @ {dir}repo?key=@private.git#subdirectory=src",
            "literal @ {dir}pkg%3Fkey=filename",
        ]
    "#})?;
    context.lock().arg("--offline").assert().success();
    insta::with_settings!({ filters => context.filters() }, {
        insta::assert_snapshot!(context.read("uv.lock"), @r#"
        version = 1
        revision = 5
        requires-python = ">=3.12"

        [options]
        exclude-newer = "2024-03-25T00:00:00Z"

        [manifest]
        build-constraints = [
            { name = "dir", directory = "[TEMP_DIR]/pkg?name?key=private-value", file-url = "pkg%3Fname" },
            { name = "git", git = "file://[TEMP_DIR]/repo%3Fkey=?subdirectory=src&rev=private.git", file-url = "file://[TEMP_DIR]/repo" },
            { name = "literal", directory = "[TEMP_DIR]/pkg?key=filename" },
        ]

        [[package]]
        name = "parent"
        version = "0.1.0"
        source = { virtual = "." }
        "#);
    });

    project.write_str(&formatdoc! {r#"
        {declaration}
        [tool.uv]
        build-constraint-dependencies = ["file @ {dir}pkg?key=private-value.whl"]
    "#})?;

    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "build-constraints-changed",
          "expected": [
            {
              "name": "file",
              "source": {
                "kind": "path",
                "url": "file://[TEMP_DIR]/pkg"
              },
              "hashes": []
            }
          ],
          "actual": [
            {
              "name": "dir",
              "source": {
                "kind": "directory",
                "url": "file://[TEMP_DIR]/pkg%3Fname",
                "editable": false,
                "virtual": false
              },
              "hashes": []
            },
            {
              "name": "git",
              "source": {
                "kind": "git",
                "url": "file://[TEMP_DIR]/repo",
                "reference": {
                  "kind": "default-branch"
                },
                "subdirectory": "src",
                "lfs": false
              },
              "hashes": []
            },
            {
              "name": "literal",
              "source": {
                "kind": "directory",
                "path": "[TEMP_DIR]/pkg?key=filename",
                "editable": false,
                "virtual": false
              },
              "hashes": []
            }
          ]
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: Build constraints differ; added: `file @ file://[TEMP_DIR]/pkg`; removed: `dir @ file://[TEMP_DIR]/pkg%3Fname`, `git @ git+file://[TEMP_DIR]/repo#subdirectory=src`, `literal @ file://[TEMP_DIR]/pkg%3Fkey=filename`

    hint: To update the lockfile, run `uv lock`.
    "#);
    Ok(())
}

#[test]
fn lock_json_build_constraint_changes() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let manifest = context.temp_dir.child("pyproject.toml");
    context
        .temp_dir
        .child("child/pyproject.toml")
        .write_str(indoc! {r#"
        [project]
        name = "child"
        version = "0.1.0"

        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    manifest.write_str(&formatdoc! {r#"
        [project]
        name = "project"
        version = "0.1.0"
        requires-python = ">=3.12"
        [tool.uv]
        package = false
        build-constraint-dependencies = [
            "child",
            {{ requirement = "setuptools @ https://example.org/setuptools-70.0.0.tar.gz?token=private-token", hashes = ["sha256:{hash}"] }},
        ]
        [tool.uv.sources]
        child = {{ path = "child", editable = true }}
    "#, hash = "0".repeat(64)})?;
    context
        .lock()
        .args(["--offline", "--no-index"])
        .assert()
        .success();
    let locked = context.read("uv.lock");
    manifest.write_str(
        &context
            .read("pyproject.toml")
            .replace("editable = true", "editable = false")
            .replace(&"0".repeat(64), &"1".repeat(64)),
    )?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--offline", "--no-index",
        "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "build-constraints-changed",
          "expected": [
            {
              "name": "child",
              "source": {
                "kind": "directory",
                "path": "[TEMP_DIR]/child",
                "editable": false,
                "virtual": false
              },
              "hashes": []
            },
            {
              "name": "setuptools",
              "source": {
                "kind": "url",
                "url": "https://example.org/setuptools-70.0.0.tar.gz"
              },
              "hashes": [
                "sha256:1111111111111111111111111111111111111111111111111111111111111111"
              ]
            }
          ],
          "actual": [
            {
              "name": "child",
              "source": {
                "kind": "directory",
                "path": "[TEMP_DIR]/child",
                "editable": true,
                "virtual": false
              },
              "hashes": []
            },
            {
              "name": "setuptools",
              "source": {
                "kind": "url",
                "url": "https://example.org/setuptools-70.0.0.tar.gz"
              },
              "hashes": [
                "sha256:0000000000000000000000000000000000000000000000000000000000000000"
              ]
            }
          ]
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: Build constraints differ; added: `child @ file://[TEMP_DIR]/child`, `setuptools @ https://example.org/setuptools-70.0.0.tar.gz (sha256:1111111111111111111111111111111111111111111111111111111111111111)`; removed: `child @ file://[TEMP_DIR]/child (editable)`, `setuptools @ https://example.org/setuptools-70.0.0.tar.gz (sha256:0000000000000000000000000000000000000000000000000000000000000000)`

    hint: To update the lockfile, run `uv lock`.
    "#);
    assert_eq!(locked, context.read("uv.lock"));
    Ok(())
}

/// Source-mode changes remain visible in both sides of a requirement mismatch.
#[test]
fn lock_check_json_script_editable_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let script = context.temp_dir.child("script.py");
    script.write_str(indoc! {r#"
        # /// script
        # requires-python = ">=3.12"
        # dependencies = ["child"]
        # [tool.uv.sources]
        # child = { path = "child", editable = true }
        # ///
    "#})?;
    context
        .temp_dir
        .child("child/pyproject.toml")
        .write_str(indoc! {r#"
        [project]
        name = "child"
        version = "0.1.0"
        requires-python = ">=3.12"
        [build-system]
        requires = ["uv_build>=0.7,<10000"]
        build-backend = "uv_build"
    "#})?;
    uv_snapshot!(context.filters(), context.lock()
        .args(["--script", "script.py", "--offline"]), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 1 package in [TIME]
    ");
    let lock = context.read("script.py.lock");
    script.write_str(indoc! {r#"
        # /// script
        # requires-python = ">=3.12"
        # dependencies = ["child"]
        # [tool.uv.sources]
        # child = { path = "child", editable = false }
        # ///
    "#})?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--script", "script.py", "--check", "--output-format", "json",
        "--preview-features", "json-output", "--offline",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/script.py.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "requirements-changed",
          "expected": [
            {
              "name": "child",
              "source": {
                "kind": "directory",
                "path": "[TEMP_DIR]/child",
                "editable": false,
                "virtual": false
              }
            }
          ],
          "actual": [
            {
              "name": "child",
              "source": {
                "kind": "directory",
                "path": "[TEMP_DIR]/child",
                "editable": true,
                "virtual": false
              }
            }
          ]
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    error: The lockfile at `script.py.lock` needs to be updated, but `--check` was provided.
      cause: Requirements changed from `child @ file://[TEMP_DIR]/child (editable)` to `child @ file://[TEMP_DIR]/child`

    hint: To update the lockfile, run `uv lock`.
    "#);
    assert_eq!(context.read("script.py.lock"), lock);
    Ok(())
}

#[test]
fn lock_report_invalid_script_metadata() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]);
    context
        .temp_dir
        .child("broken.py")
        .write_str("# /// script\n# dependencies = !\n# ///\n")?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--script", "broken.py", "--output-format", "json",
    ]), @r#"
    exit_code: 2 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "status": {
        "kind": "indeterminate"
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    warning: The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features json-output` to disable this warning.
    error: TOML parse error at line 1, column 16
      |
    1 | dependencies = !
      |                ^
    string values must be quoted, expected literal string
    "#);
    Ok(())
}

/// Resolution can prove a change even if the replacement cannot be written.
#[cfg(unix)]
#[test]
fn lock_report_failed_commit() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let project = context.temp_dir.child("project");
    let manifest = project.child("pyproject.toml");
    manifest.write_str("[project]\nname = 'demo'\nversion = '1'\nrequires-python = '>=3.12'\n")?;
    context
        .lock()
        .arg("--offline")
        .current_dir(&project)
        .assert()
        .success();
    let lock = project.child("uv.lock");
    let before = fs_err::read(&lock)?;
    manifest.write_str("[project]\nname = 'demo'\nversion = '2'\nrequires-python = '>=3.12'\n")?;

    let _guard = ReadOnlyDirectoryGuard::new(project.path())?;
    // Privileged processes may write through read-only directory permissions.
    if fs_err::File::create(project.join("probe")).is_ok() {
        return Ok(());
    }

    uv_snapshot!(context.filters(), context.lock()
        .current_dir(&project)
        .args(["--refresh", "--output-format", "json", "--preview-features", "json-output"]), @r#"
    exit_code: 2 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/project/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "lock-changed"
        }
      },
      "dry_run": false
    }

    ----- stderr -----
    Using CPython 3.12.[X] interpreter at: [PYTHON-3.12]
    Resolved 1 package in [TIME]
    error: Permission denied (os error 13) at path "[TEMP_DIR]/project/[TMP]"
    "#);
    assert_eq!(fs_err::read(&lock)?, before);
    Ok(())
}

/// Renaming a project to a forked dependency leaves several locked packages with the new name.
#[test]
fn lock_check_json_ambiguous_root() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let project = context.temp_dir.child("pyproject.toml");
    project.write_str(indoc! {r#"
        [project]
        name = "project"
        version = "1.0"
        requires-python = ">=3.12"
        dependencies = [
            "ok==1.0.0; sys_platform == 'win32'",
            "ok==2.0.0; sys_platform != 'win32'",
        ]
    "#})?;
    context
        .lock()
        .args(["--offline", "--no-index", "--find-links"])
        .arg(context.workspace_root.join("test/links"))
        .assert()
        .success();
    project.write_str(indoc! {r#"
        [project]
        name = "ok"
        version = "1.0"
        requires-python = ">=3.12"

        [tool.uv]
        package = true
    "#})?;
    uv_snapshot!(context.filters(), context.lock().args([
        "--check", "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "ambiguous-root",
          "package": "ok"
        }
      },
      "action": "check",
      "dry_run": false
    }

    ----- stderr -----
    Resolved 1 package in [TIME]
    error: The lockfile at `uv.lock` needs to be updated, but `--check` was provided.
      cause: Multiple locked packages match workspace member `ok`

    hint: To update the lockfile, run `uv lock`.
    "#);

    uv_snapshot!(context.filters(), context.lock().args([
        "--check-exists", "--offline", "--output-format", "json", "--preview-features", "json-output",
    ]), @r#"
    exit_code: 1 (failure)
    ----- stdout -----
    {
      "schema": {
        "version": "preview"
      },
      "path": "[TEMP_DIR]/uv.lock",
      "status": {
        "kind": "stale",
        "reason": {
          "kind": "ambiguous-root",
          "package": "ok"
        }
      },
      "action": "use",
      "dry_run": false
    }

    ----- stderr -----
    error: The lockfile at `uv.lock` needs to be updated, but `--check-exists` was provided.
      cause: Multiple locked packages match workspace member `ok`

    hint: To update the lockfile, run `uv lock`.
    "#);
    Ok(())
}
