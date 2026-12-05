//! Check that each command emits the payloads described by its generated schema.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use assert_cmd::assert::OutputAssertExt;
use assert_fs::fixture::{FileWriteStr, PathChild};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use uv_test::{TestContext, make_project};

fn schema(name: &str) -> Result<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/reference/internals")
        .join(format!("{name}.schema.json"));
    let contents = fs_err::read(&path)?;
    serde_json::from_slice(&contents).with_context(|| format!("Reading {}", path.display()))
}

/// Check the schema and format parity against the same fixture.
fn check_reports(
    name: &str,
    command: impl Fn() -> Command,
    args: &[&str],
    code: i32,
) -> Result<()> {
    let run = |format: &str| {
        command()
            .args(args)
            .args(["--output-format", format, "--preview-features", "jsonl"])
            .assert()
            .code(code)
    };
    let json = run("json");
    let jsonl = run("jsonl");
    let report: Value = serde_json::from_slice(&json.get_output().stdout)?;
    jsonschema::validator_for(&schema(name)?)?
        .validate(&report)
        .map_err(jsonschema::ValidationError::to_owned)?;
    let (_, result) = validate_stream(name, &jsonl.get_output().stdout, code)?;
    assert_eq!(report, result, "{name}");
    Ok(())
}

fn validate_stream(name: &str, jsonl: &[u8], code: i32) -> Result<(Vec<Value>, Value)> {
    let records = jsonschema::validator_for(&schema(&format!("{name}.jsonl"))?)?;
    let stdout = std::str::from_utf8(jsonl)?;
    let mut active = BTreeSet::new();
    let mut progress = Vec::new();
    let mut result = None;
    for line in stdout.lines() {
        ensure!(result.is_none(), "Record after the final result: {line}");
        let mut row: Value = serde_json::from_str(line)?;
        records
            .validate(&row)
            .map_err(jsonschema::ValidationError::to_owned)?;
        if row["type"] == "result" {
            assert_eq!(row["outcome"], "completed", "{line}");
            assert_eq!(row["exit_code"], code, "{line}");
            result = Some(row["data"].take());
            continue;
        }
        if let Some(id) = row["id"].as_str() {
            match row["status"].as_str() {
                Some("started") => {
                    ensure!(active.insert(id.to_owned()), "Repeated operation: {line}");
                }
                Some("completed" | "failed") => {
                    ensure!(active.remove(id), "Unknown operation: {line}");
                }
                _ => ensure!(active.contains(id), "Unknown operation: {line}"),
            }
        }
        progress.push(row);
    }
    ensure!(active.is_empty(), "Unfinished operations: {active:?}");
    Ok((progress, result.context("Missing terminal result")?))
}

#[test]
fn workspace_metadata_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    context.sync().arg("--offline").assert().success();
    check_reports(
        "metadata",
        || context.workspace_metadata(),
        &["--frozen"],
        0,
    )
}

#[test]
fn fresh_lock_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    context.lock().arg("--offline").assert().success();
    check_reports("lock", || context.lock(), &["--check", "--offline"], 0)
}

#[test]
fn stale_lock_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let project = context.temp_dir.child("pyproject.toml");
    project
        .write_str("[project]\nname = 'fixture'\nversion = '1.0'\nrequires-python = '>=3.10'\n")?;
    context.lock().arg("--offline").assert().success();
    project
        .write_str("[project]\nname = 'fixture'\nversion = '2.0'\nrequires-python = '>=3.10'\n")?;
    check_reports("lock", || context.lock(), &["--check", "--offline"], 1)
}

#[test]
fn sync_changes_match_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    context.lock().arg("--offline").assert().success();
    check_reports("sync", || context.sync(), &["--dry-run", "--offline"], 0)
}

#[test]
fn build_progress_matches_record_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    let output = context
        .sync()
        .args(["--offline", "--output-format", "jsonl"])
        .assert()
        .success();
    let (progress, _) = validate_stream("sync", &output.get_output().stdout, 0)?;
    assert!(
        progress.iter().any(|row| {
            row["phase"] == "build" && row["status"] == "completed" && row["id"].is_string()
        }),
        "Missing completed build: {progress:?}"
    );
    Ok(())
}

#[test]
fn project_version_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    check_reports("version", || context.version(), &[], 0)
}

#[test]
fn self_version_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]);
    check_reports("self-version", || context.self_version(), &[], 0)
}

#[test]
fn audit_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    context.lock().arg("--offline").assert().success();
    check_reports("audit", || context.audit(), &[], 0)
}

#[tokio::test]
async fn tool_audit_matches_report_schema() -> Result<()> {
    let context = installed_tool();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/querybatch"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "vulns": [] }]
        })))
        .mount(&server)
        .await;
    check_reports(
        "tool-audit",
        || context.tool_audit(),
        &["basic-app", "--service-url", &server.uri()],
        0,
    )
}

#[test]
fn installed_python_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12").with_managed_python_dirs();
    check_reports(
        "python-list",
        || context.python_list(),
        &["--only-installed"],
        0,
    )
}

#[test]
#[cfg(feature = "test-python-managed")]
fn managed_python_upgrade_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]).with_managed_python_dirs();
    context.python_install().arg("3.12").assert().success();
    check_reports(
        "python-upgrade",
        || context.python_upgrade(),
        &["3.12", "--offline"],
        0,
    )
}

fn installed_tool() -> TestContext {
    let context = uv_test::test_context!("3.13").with_tool_dirs();
    let wheel = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test/links/basic_app-0.1.0-py3-none-any.whl");
    context
        .tool_install()
        .args(["--offline", "--preview-features", "tool-install-locks"])
        .arg(wheel)
        .assert()
        .success();
    context
}

#[test]
fn installed_tool_matches_report_schema() -> Result<()> {
    let context = installed_tool();
    fs_err::create_dir(context.temp_dir.join("tools").join("missing-receipt"))?;
    check_reports("tool-list", || context.tool_list(), &[], 0)
}

#[test]
fn missing_dependency_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let dist = context.site_packages().join("sample-1.0.dist-info");
    fs_err::create_dir_all(&dist)?;
    fs_err::write(
        dist.join("METADATA"),
        "Metadata-Version: 2.3\nName: sample\nVersion: 1.0\nRequires-Dist: missing\n",
    )?;
    check_reports("pip-check", || context.pip_check(), &[], 1)
}

#[test]
fn lock_schema_requires_a_stale_lock_for_a_nonzero_completed_exit() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("lock.jsonl")?)?;
    let mut result = json!({
        "type": "result", "protocol_version": 1, "command": "lock",
        "producer": {"version": "0.13.12"}, "outcome": "completed", "exit_code": 1,
        "data": {
            "schema": {"version": "preview"}, "action": "use",
            "dry_run": false, "status": {"kind": "fresh"}
        }
    });
    assert!(!validator.is_valid(&result));
    result["data"]["status"] = json!({"kind":"stale","reason":{"kind":"missing-lockfile"}});
    assert!(validator.is_valid(&result));
    Ok(())
}

#[test]
fn pip_check_schema_requires_diagnostics_for_a_nonzero_completed_exit() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("pip-check.jsonl")?)?;
    let mut result = json!({
        "type":"result", "protocol_version":1, "command":"pip check",
        "producer":{"version":"0.13.12"}, "outcome":"completed", "exit_code":0,
        "data":{
            "schema":{"version":"preview"},
            "environment":{"path":"/venv", "python":{
                "key":"cpython-3.12.0-linux-x86_64-gnu", "path":"/venv/bin/python",
                "version":"3.12.0", "implementation":"cpython"
            }},
            "target":{"python_version":"3.12.0", "python_platform":null},
            "packages_checked":2, "diagnostics":[]
        }
    });
    assert!(validator.is_valid(&result));
    result["exit_code"] = json!(1);
    assert!(!validator.is_valid(&result));
    result["data"]["diagnostics"] = json!([{
        "kind":"duplicate-package", "package":"sample", "paths":["sample-1.0.dist-info", "sample-2.0.dist-info"]
    }]);
    assert!(validator.is_valid(&result));
    result["exit_code"] = json!(0);
    assert!(!validator.is_valid(&result));
    Ok(())
}

#[test]
fn audit_schemas_require_vulnerabilities_for_a_nonzero_completed_exit() -> Result<()> {
    let statuses = json!([{"name":"sample", "status":"quarantined", "reason":null}]);
    let vulnerability = json!({
        "dependency":{"name":"sample", "version":"1.0"}, "id":"OSV-1", "display_id":"OSV-1",
        "summary":null, "description":null, "link":null, "aliases":[], "fix_versions":[],
        "published":null, "modified":null
    });
    let mut clean = json!({
        "summary":{"audited_packages":1,"adverse_statuses":1,"vulnerabilities":0},
        "adverse_statuses":statuses, "vulnerabilities":[]
    });
    let mut affected = clean.clone();
    affected["summary"]["vulnerabilities"] = json!(1);
    affected["vulnerabilities"] = json!([vulnerability]);
    let check = |command: &str, mut data: Value, expected: u8| -> Result<()> {
        data["schema"] = json!({"version":"preview"});
        let name = format!("{}.jsonl", command.replace(' ', "-"));
        let validate = jsonschema::validator_for(&schema(&name)?)?;
        for code in [0, 1] {
            let record = json!({
                "type":"result","protocol_version":1,"producer":{"version":"0.13.12"},
                "outcome":"completed","command":command,"exit_code":code,"data":data
            });
            assert_eq!(validate.is_valid(&record), code == expected, "{record}");
        }
        Ok(())
    };
    check("audit", clean.clone(), 0)?;
    check("audit", affected.clone(), 1)?;
    clean["name"] = json!("first");
    affected["name"] = json!("second");
    check("tool audit", json!({"tools":[]}), 0)?;
    check("tool audit", json!({"tools":[clean]}), 0)?;
    check("tool audit", json!({"tools":[clean, affected]}), 1)
}

#[test]
fn audit_schemas_require_summary_counts_to_agree_with_empty_findings() -> Result<()> {
    let audit = jsonschema::validator_for(&schema("audit")?)?;
    let mut data = json!({
        "schema": {"version": "preview"},
        "summary": {"audited_packages": 1, "vulnerabilities": 0, "adverse_statuses": 0},
        "vulnerabilities": [], "adverse_statuses": []
    });
    assert!(audit.is_valid(&data));
    data["summary"]["vulnerabilities"] = json!(1);
    assert!(!audit.is_valid(&data));
    data["summary"]["vulnerabilities"] = json!(0);
    data["adverse_statuses"] = json!([{"name":"sample","status":"quarantined","reason":null}]);
    assert!(!audit.is_valid(&data));

    let tools = jsonschema::validator_for(&schema("tool-audit")?)?;
    let version = data.as_object_mut().unwrap().remove("schema").unwrap();
    data["name"] = json!("probe");
    let mut result = json!({"schema": version, "tools": [data]});
    assert!(!tools.is_valid(&result));
    result["tools"][0]["summary"]["adverse_statuses"] = json!(1);
    assert!(tools.is_valid(&result));
    Ok(())
}

fn metadata_definition(name: &str) -> Result<jsonschema::Validator> {
    definition("metadata", name)
}

fn definition(report: &str, name: &str) -> Result<jsonschema::Validator> {
    let document = schema(report)?;
    Ok(jsonschema::validator_for(&json!({
        "$schema": document["$schema"],
        "$defs": document["$defs"],
        "$ref": format!("#/$defs/{name}"),
    }))?)
}

#[test]
fn schema_requires_one_local_location() -> Result<()> {
    let requirement = definition("pip-check", "RequirementSourceReport")?;
    let editable = definition("tool-list", "LocalSourceLocation")?;
    for (source, mut location) in [
        (&requirement, json!({"kind":"path"})),
        (
            &requirement,
            json!({"kind":"directory","editable":false,"virtual":false}),
        ),
        (&editable, json!({})),
    ] {
        assert!(!source.is_valid(&location));
        location["url"] = json!("file:///local/pkg?query");
        assert!(!source.is_valid(&location));
        location["url"] = json!("https://example.com/pkg");
        assert!(!source.is_valid(&location));
        location["url"] = json!("file:///local/pkg");
        assert!(source.is_valid(&location));
        location["path"] = json!("/local/pkg");
        assert!(!source.is_valid(&location));
        location.as_object_mut().unwrap().remove("url");
        assert!(source.is_valid(&location));
    }
    Ok(())
}

#[test]
fn metadata_schema_distinguishes_wheel_locations() -> Result<()> {
    let wheel = metadata_definition("MetadataWheel")?;
    assert!(wheel.is_valid(&json!({"filename":"a.whl"})));
    assert!(wheel.is_valid(&json!({"filename":"a.whl","url":"https://example.org/a.whl"})));
    assert!(wheel.is_valid(&json!({"filename":"a.whl","path":"wheels/a.whl","size":0})));
    assert!(!wheel.is_valid(&json!({"filename":"a.whl","url":17})));
    assert!(!wheel.is_valid(&json!({"filename":"a.whl","path":[]})));
    assert!(
        !wheel.is_valid(
            &json!({"filename":"a.whl","url":"https://example.org/a.whl","path":"a.whl"})
        )
    );
    assert!(!wheel.is_valid(&json!({"filename":"a.whl","size":null})));
    assert!(!wheel.is_valid(&json!({"filename":"a.whl","size":-1})));
    assert!(!wheel.is_valid(&json!({"filename":"a.whl","hashes":{}})));
    Ok(())
}

#[test]
fn metadata_schema_distinguishes_sources() -> Result<()> {
    let source = metadata_definition("MetadataSource")?;
    assert!(source.is_valid(&json!({"git":"https://example.org/repo"})));
    assert!(!source.is_valid(&json!({"git":"https://example.org/repo","path":"a.whl"})));
    let sdist = metadata_definition("MetadataSourceDist")?;
    assert!(sdist.is_valid(&json!({"url":"https://example.org/a.tar.gz"})));
    assert!(!sdist.is_valid(&json!({"url":"https://example.org/a.tar.gz","path":"a.tar.gz"})));
    let origin = metadata_definition("DirectUrl")?;
    let sha1 = "ab01".repeat(10);
    let sha256 = "ab01".repeat(16);
    for (kind, id, expected) in [
        ("git", sha1.as_str(), true),
        ("git", &sha256, true),
        ("git", "abcd", false),
        ("git", &"x".repeat(40), false),
        ("hg", &sha1, true),
        ("hg", &sha256, false),
        ("svn", "123", true),
        ("svn", "1\n", false),
        ("bzr", "name@example.org-3", true),
        ("bzr", "\u{feff}", false),
    ] {
        let item = json!({"url":"https://example.org/repo","vcs_info":{"vcs":kind,"commit_id":id}});
        assert_eq!(origin.is_valid(&item), expected, "{item}");
    }
    assert!(!origin.is_valid(&json!({"url":"https://example.org/repo","vcs_info":{"vcs":"git"}})));
    assert!(!origin.is_valid(
        &json!({"url":"https://example.org/repo","vcs_info":{"vcs":"git","commit_id":""}})
    ));
    assert!(origin.is_valid(&json!({"url":"file://server/share","dir_info":{}})));
    assert!(!origin.is_valid(&json!({"url":"https://example.org/repo","dir_info":{}})));
    assert!(!origin.is_valid(&json!({"url":"file:///a","dir_info":{},"archive_info":{}})));
    Ok(())
}

#[test]
fn metadata_schema_describes_module_discovery_coverage() -> Result<()> {
    let schema = metadata_definition("ModuleDiscovery")?;
    for valid in [
        json!({"kind":"record"}),
        json!({"kind":"partial","limitations":["editable","path-file"]}),
        json!({"kind":"unavailable","reason":"missing-record"}),
    ] {
        assert!(schema.is_valid(&valid), "{valid}");
    }
    for invalid in [
        json!({"kind":"record","reason":"missing-record"}),
        json!({"kind":"partial","limitations":[]}),
        json!({"kind":"partial","limitations":["editable","editable"]}),
        json!({"kind":"unavailable"}),
        json!({"kind":"unavailable","reason":"editable"}),
    ] {
        assert!(!schema.is_valid(&invalid), "{invalid}");
    }
    Ok(())
}

#[test]
fn metadata_schema_requires_complete_dependency_declarations() -> Result<()> {
    let package = metadata_definition("MetadataInstalledPackage")?;
    let mut installed = json!({"name":"example","version":"1","path":"example-1.dist-info","editable":false,"module_discovery":{"kind":"record"}});
    assert!(package.is_valid(&installed));
    installed["requires_python"] = json!(">=3.12");
    assert!(!package.is_valid(&installed));
    let mut missing_requires_dist = installed.clone();
    missing_requires_dist["provides_extra"] = json!([]);
    assert!(!package.is_valid(&missing_requires_dist));
    installed["requires_dist"] = json!([]);
    assert!(!package.is_valid(&installed));
    installed["provides_extra"] = json!([]);
    assert!(package.is_valid(&installed));
    installed["direct_url"] = Value::Null;
    assert!(!package.is_valid(&installed));
    Ok(())
}

#[test]
fn discovery_failure_matches_record_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let output = context
        .version()
        .args([
            "--output-format",
            "jsonl",
            "--preview-features",
            "jsonl",
            "--no-progress",
        ])
        .assert()
        .code(2);
    let result: Value = serde_json::from_slice(&output.get_output().stdout)?;
    jsonschema::validator_for(&schema("version.jsonl")?)?
        .validate(&result)
        .map_err(jsonschema::ValidationError::to_owned)?;
    assert_eq!(result["outcome"], "failed");
    assert_eq!(result["exit_code"], 2);
    assert!(result.get("data").is_none());
    Ok(())
}

#[test]
fn result_schema_distinguishes_completed_and_failed_outcomes() -> Result<()> {
    let record = jsonschema::validator_for(&schema("python-list.jsonl")?)?;
    let mut result = json!({"type":"result","protocol_version":1,"command":"python list","producer":{"version":"0.13.12"},"outcome":"completed","exit_code":0,"data":[]});
    assert!(record.is_valid(&result));
    result["protocol_version"] = json!(2);
    assert!(!record.is_valid(&result));
    result["protocol_version"] = json!(1);
    result["error"] = json!({"kind":"http-error","http_status":500,"message":"Server error"});
    assert!(!record.is_valid(&result));
    result["outcome"] = json!("failed");
    result["exit_code"] = json!(2);
    assert!(record.is_valid(&result));
    result["data"] = Value::Null;
    assert!(!record.is_valid(&result));
    result.as_object_mut().unwrap().remove("data");
    assert!(record.is_valid(&result));
    result["error"]
        .as_object_mut()
        .unwrap()
        .remove("http_status");
    assert!(!record.is_valid(&result));
    Ok(())
}

#[test]
fn result_schema_identifies_the_command_and_its_exit_codes() -> Result<()> {
    let validate = jsonschema::validator_for(&schema("python-list.jsonl")?)?;
    let mut result = json!({
        "type":"result","protocol_version":1,"command":"python list",
        "producer":{"version":"0.13.12"},"outcome":"completed","exit_code":0,"data":[]
    });
    assert!(validate.is_valid(&result));
    result["command"] = json!("tool list");
    assert!(!validate.is_valid(&result));
    result["command"] = json!("python list");
    for code in [1, 2, 255] {
        result["exit_code"] = json!(code);
        assert!(!validate.is_valid(&result));
    }
    result["outcome"] = json!("failed");
    result["error"] = json!({"kind":"http-error","message":"Server error","http_status":503,"origin":"https://example.org"});
    for code in [0, 3, 255] {
        result["exit_code"] = json!(code);
        assert!(!validate.is_valid(&result));
    }
    for code in [1, 2] {
        result["exit_code"] = json!(code);
        assert!(validate.is_valid(&result));
    }
    result["error"]["origin"] = json!("https://user@example.org/path");
    assert!(!validate.is_valid(&result));
    result["error"] = json!({"kind":"invalid-request","reason":{"kind":"missing-extra","name":"dev"},"message":"Missing extra"});
    assert!(validate.is_valid(&result));
    result["error"]["reason"] = json!({"kind":"missing-extra"});
    assert!(!validate.is_valid(&result));
    Ok(())
}

#[test]
fn progress_schema_matches_phase_and_status() -> Result<()> {
    let validate = jsonschema::validator_for(&schema("jsonl-progress")?)?;
    let subject = json!({"kind":"package","name":"pkg"});
    let mut record =
        json!({"type":"progress","protocol_version":1,"phase":"resolve","status":"started"});
    assert!(validate.is_valid(&record));
    record["input_requirements"] = json!(4);
    assert!(validate.is_valid(&record));
    record.as_object_mut().unwrap().remove("input_requirements");

    record["status"] = json!("updated");
    assert!(!validate.is_valid(&record));
    record["subject"] = subject;
    assert!(validate.is_valid(&record));
    record["input_requirements"] = json!(4);
    assert!(!validate.is_valid(&record));
    record.as_object_mut().unwrap().remove("input_requirements");

    record["phase"] = json!("download");
    record["unit"] = json!("bytes");
    record["completed"] = json!(100);
    assert!(!validate.is_valid(&record));
    record["id"] = json!(1);
    assert!(!validate.is_valid(&record));
    record["id"] = json!("9007199254740993");
    assert!(validate.is_valid(&record));
    record["subject"]["name"] = json!("Foo_Bar");
    assert!(!validate.is_valid(&record));
    record["subject"]["name"] = json!("foo-bar");
    record["status"] = json!("started");
    assert!(!validate.is_valid(&record));
    record["completed"] = json!(0);
    assert!(validate.is_valid(&record));
    record["status"] = json!("updated");
    assert!(!validate.is_valid(&record));
    record["completed"] = json!(100);
    let subject = record.as_object_mut().unwrap().remove("subject").unwrap();
    assert!(!validate.is_valid(&record));
    record["subject"] = subject;
    record["unit"] = json!("packages");
    assert!(!validate.is_valid(&record));

    record.as_object_mut().unwrap().remove("id");
    record["phase"] = json!("install");
    assert!(!validate.is_valid(&record));
    record["total"] = json!(100);
    assert!(validate.is_valid(&record));
    record["completed"] = json!(0);
    assert!(!validate.is_valid(&record));
    record["completed"] = json!(100);
    record["status"] = json!("completed");
    assert!(!validate.is_valid(&record));
    record.as_object_mut().unwrap().remove("subject");
    assert!(validate.is_valid(&record));
    Ok(())
}

#[test]
fn command_schemas_describe_their_own_progress() -> Result<()> {
    let resolve =
        json!({"type": "progress", "protocol_version": 1, "phase": "resolve", "status": "started"});
    for command in [
        "self-version",
        "pip-check",
        "python-list",
        "tool-list",
        "tool-audit",
    ] {
        let validator = jsonschema::validator_for(&schema(&format!("{command}.jsonl"))?)?;
        assert!(!validator.is_valid(&resolve), "{command}");
    }

    let project = jsonschema::validator_for(&schema("lock.jsonl")?)?;
    let python = jsonschema::validator_for(&schema("python-upgrade.jsonl")?)?;
    assert!(project.is_valid(&resolve));
    let mut transfer = json!({
        "type": "progress", "protocol_version": 1, "phase": "download", "status": "started",
        "subject": {"kind": "package", "name": "pkg"}, "id": "0", "completed": 0, "unit": "bytes",
    });
    assert!(project.is_valid(&transfer));
    assert!(!python.is_valid(&transfer));
    transfer["phase"] = json!("extract");
    assert!(!project.is_valid(&transfer));
    transfer["subject"] = json!({
        "kind": "python", "key": "cpython-3.12.0-linux-x86_64-gnu",
        "implementation": "cpython", "version": "3.12.0",
    });
    assert!(python.is_valid(&transfer));
    assert!(project.is_valid(&transfer));
    Ok(())
}

#[test]
fn selection_schema_requires_evidence_for_a_match() -> Result<()> {
    let selection = metadata_definition("MetadataInstalledSelection")?;
    let mut value = json!({"resolution_id":"pkg","kind":"ambiguous"});
    assert!(selection.is_valid(&value));
    value["kind"] = json!("matched");
    assert!(!selection.is_valid(&value));
    value["evidence"] = json!(["name", "version"]);
    assert!(selection.is_valid(&value));
    value["evidence"] = json!(["origin"]);
    assert!(!selection.is_valid(&value));
    Ok(())
}

#[test]
fn metadata_schema_requires_one_entry_point_and_a_graph() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("metadata")?)?;
    let root = json!({"id": "workspace", "path": "/project"});
    let mut report = json!({
        "schema": {"version": "preview"},
        "workspace_root": "/project",
        "requires_python": ">=3.10",
        "conflicts": {"sets": []},
        "resolution": {"workspace": {"kind": "workspace", "path": "/project", "dependencies": []}},
    });
    assert!(!validator.is_valid(&report));
    report["workspace"] = root;
    assert!(validator.is_valid(&report));
    report["script"] = json!({"id": "script", "path": "/script.py"});
    assert!(!validator.is_valid(&report));
    report.as_object_mut().unwrap().remove("script");
    report["resolution"] = json!({});
    assert!(!validator.is_valid(&report));
    Ok(())
}

#[test]
fn sync_schema_requires_matching_target_details() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("sync")?)?;
    let mut report = json!({
        "schema": {"version": "preview"},
        "dry_run": false,
        "target": "project",
        "project": {"path": "/p", "workspace": {"path": "/p"}},
        "sync": {
            "environment": {"path": "/env", "python": {
                "key": "cpython-3.12.0-linux-x86_64-gnu", "path": "/env/bin/python",
                "version": "3.12.0", "implementation": "cpython",
            }},
            "action": "update",
            "changes": [],
        },
        "lock": {"path": "uv.lock", "action": "check"},
    });
    assert!(validator.is_valid(&report));

    let stream = jsonschema::validator_for(&schema("sync.jsonl")?)?;
    let mut result = json!({
        "type": "result", "protocol_version": 1, "command": "sync",
        "producer": {"version": "0.13.12"}, "outcome": "completed", "exit_code": 1,
        "data": report
    });
    assert!(!stream.is_valid(&result));
    result["data"]["dry_run"] = json!(true);
    assert!(stream.is_valid(&result));

    report["lock"] = Value::Null;
    assert!(!validator.is_valid(&report));
    let project = report.as_object_mut().unwrap().remove("project").unwrap();
    report["target"] = json!("script");
    assert!(!validator.is_valid(&report));
    report["script"] = json!({"path": "/script.py"});
    assert!(validator.is_valid(&report));
    report["project"] = project;
    assert!(!validator.is_valid(&report));
    Ok(())
}

fn python_identity() -> Value {
    json!({
        "key": "cpython-3.13.1-linux-x86_64-gnu",
        "version": "3.13.1",
        "version_parts": {"major": 3, "minor": 13, "patch": 1},
        "os": "linux",
        "variant": "default",
        "implementation": "cpython",
        "arch": "x86_64",
        "libc": "gnu",
    })
}

#[test]
fn python_list_schema_distinguishes_installations_and_downloads() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("python-list")?)?;
    let mut entries = json!([python_identity()]);
    entries[0]["path"] = Value::Null;
    entries[0]["url"] = Value::Null;
    entries[0]["symlink"] = Value::Null;
    assert!(!validator.is_valid(&entries));
    entries[0]["url"] = json!("https://example.org/python.tar.gz");
    assert!(validator.is_valid(&entries));
    entries[0]["symlink"] = json!("python3");
    assert!(!validator.is_valid(&entries));
    entries[0]["symlink"] = Value::Null;
    entries[0]["path"] = json!("/usr/bin/python");
    assert!(!validator.is_valid(&entries));
    entries[0]["url"] = Value::Null;
    assert!(validator.is_valid(&entries));
    entries[0]["symlink"] = json!("python3");
    assert!(validator.is_valid(&entries));
    entries[0]["version_parts"]["patch"] = json!(256);
    assert!(!validator.is_valid(&entries));
    Ok(())
}

#[test]
fn python_upgrade_schema_distinguishes_completed_and_partial_changes() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("python-upgrade")?)?;
    let valid = |entry: &Value| {
        validator
            .is_valid(&json!({"schema": {"version": "preview"}, "upgrades": [entry], "errors": []}))
    };
    let check_destination = |entry: &Value| {
        assert!(valid(entry), "{entry}");
        for field in ["target", "to"] {
            let mut missing = entry.clone();
            missing[field] = Value::Null;
            assert!(!valid(&missing), "{missing}");
        }
    };
    let mut installation = python_identity();
    installation["path"] = json!("/managed");
    installation["build"] = Value::Null;
    let target = json!({"key": installation["key"], "build": null});
    let mut entry = json!({
        "request": "3.13",
        "target": null,
        "outcome": "not-completed",
        "from": [],
        "to": null,
        "executables": [],
    });
    assert!(valid(&entry));
    entry["to"] = installation.clone();
    assert!(!valid(&entry));
    entry["target"] = target;
    assert!(valid(&entry));
    entry["outcome"] = json!("installed");
    check_destination(&entry);
    entry["from"] = json!([installation]);
    assert!(!valid(&entry));
    for outcome in ["upgraded", "reinstalled", "no-op"] {
        entry["outcome"] = json!(outcome);
        entry["from"] = json!([]);
        assert!(!valid(&entry));
        entry["from"] = json!([installation]);
        check_destination(&entry);
    }
    entry["to"] = Value::Null;
    entry["outcome"] = json!("failed");
    assert!(!valid(&entry));
    entry["errors"] = json!([]);
    assert!(!valid(&entry));
    entry["errors"] = json!([{"kind": "download"}]);
    assert!(valid(&entry));
    entry["to"] = installation;
    entry["errors"] = json!([{"kind": "finalize"}]);
    assert!(valid(&entry));
    entry["outcome"] = json!("no-op");
    assert!(!valid(&entry));
    entry.as_object_mut().unwrap().remove("errors");
    assert!(valid(&entry));
    entry["outcome"] = json!("updated-executables");
    assert!(!valid(&entry));
    entry["executables"] = json!([{"path": "/bin/python", "from": null, "to": entry["to"]}]);
    check_destination(&entry);
    entry["from"] = json!([]);
    assert!(!valid(&entry));
    entry["from"] = json!([entry["to"]]);
    entry["outcome"] = json!("no-op");
    assert!(!valid(&entry));
    Ok(())
}

#[test]
fn python_upgrade_schema_requires_nonempty_additional_changes() -> Result<()> {
    let validator = jsonschema::validator_for(&schema("python-upgrade")?)?;
    let mut installed = python_identity();
    installed["path"] = json!("/managed");
    installed["build"] = Value::Null;
    let mut report = json!({
        "schema": {"version": "preview"},
        "upgrades": [],
        "errors": [],
    });
    assert!(validator.is_valid(&report));
    report["additional_executables"] =
        json!([{"path": "/bin/python3", "from": null, "to": installed}]);
    assert!(validator.is_valid(&report));
    report["additional_executables"] = json!([]);
    assert!(!validator.is_valid(&report));
    report["additional_executables"] = Value::Null;
    assert!(!validator.is_valid(&report));
    Ok(())
}

#[test]
fn metadata_schema_requires_hash_syntax_and_relative_subdirectories() -> Result<()> {
    let origin = metadata_definition("DirectUrl")?;
    let mut item = json!({"url":"https://example.org/source.zip","archive_info":{}});
    for (archive, expected) in [
        (json!({}), true),
        (json!({"hash":"future-digest=aB01"}), true),
        (json!({"hashes":{"sha256":"ab".repeat(32)}}), true),
        (json!({"hash":"not-a-hash"}), false),
        (json!({"hash":"=aa"}), false),
        (json!({"hash":"sha256=a"}), false),
        (json!({"hashes":{"sha256":""}}), false),
        (json!({"hashes":{"": "aa"}}), false),
        (json!({"hashes":{"sha256":"zz"}}), false),
        (json!({"hashes":{"name\n":"aa"}}), false),
        (json!({"hashes":{"name":"aa\n"}}), false),
    ] {
        item["archive_info"] = archive;
        assert_eq!(origin.is_valid(&item), expected, "{item}");
    }
    item["archive_info"] = json!({});
    for (path, expected) in [
        ("src/pkg", true),
        (".", true),
        ("/absolute", false),
        (r"C:\absolute", false),
        (r"\\server\share", false),
        ("src/\0", false),
    ] {
        item["subdirectory"] = json!(path);
        assert_eq!(origin.is_valid(&item), expected, "{item}");
    }
    Ok(())
}

#[test]
fn metadata_schema_uses_the_published_conflict_names() -> Result<()> {
    let kind = metadata_definition("MetadataConflictKind")?;
    assert!(kind.is_valid(&json!("Project")));
    assert!(kind.is_valid(&json!({"Group": "dev"})));
    assert!(kind.is_valid(&json!({"Extra": "test"})));
    assert!(!kind.is_valid(&json!({"Extra": "a--b"})));
    assert!(!kind.is_valid(&json!({"Group": "dev\n"})));
    Ok(())
}

fn check_json(name: &str, command: &mut Command) -> Result<()> {
    let output = command.assert().success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout)?;
    jsonschema::validator_for(&schema(name)?)?
        .validate(&report)
        .map_err(jsonschema::ValidationError::to_owned)?;
    Ok(())
}

#[test]
fn pip_install_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.13");
    check_json(
        "pip-install",
        context
            .pip_install()
            .args(["--offline", "--output-format", "json"])
            .arg(
                context
                    .workspace_root
                    .join("test/links/basic_app-0.1.0-py3-none-any.whl"),
            ),
    )
}

#[test]
fn pip_sync_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.13");
    context
        .temp_dir
        .child("requirements.txt")
        .write_str("basic-app==0.1.0\n")?;
    check_json(
        "pip-sync",
        context
            .pip_sync()
            .args([
                "requirements.txt",
                "--offline",
                "--output-format",
                "json",
                "--find-links",
            ])
            .arg(context.workspace_root.join("test/links")),
    )
}

#[test]
fn pip_list_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.13");
    context
        .pip_install()
        .arg("--offline")
        .arg(
            context
                .workspace_root
                .join("test/links/basic_app-0.1.0-py3-none-any.whl"),
        )
        .assert()
        .success();
    check_json("pip-list", context.pip_list().args(["--format", "json"]))
}

#[test]
fn tree_matches_report_schema() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    make_project(context.temp_dir.path(), "fixture", "")?;
    check_json(
        "tree",
        context.tree().args(["--offline", "--format", "json"]),
    )
}
