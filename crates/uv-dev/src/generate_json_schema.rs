use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

use anstream::println;
use anyhow::{Context, Result, bail};
use pretty_assertions::StrComparison;
use schemars::transform::{RecursiveTransform, Transform};
use schemars::{JsonSchema, Schema};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uv_cli::JsonlCommand;
use uv_command_support::report::report_schemas;

use uv_settings::Options as SettingsOptions;
use uv_workspace::pyproject::ToolUv as WorkspaceOptions;

use crate::ROOT_DIR;
use crate::generate_all::Mode;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
// The names and docstrings of this struct and the types it contains are used as `title` and
// `description` in uv.schema.json, see https://github.com/SchemaStore/schemastore/blob/master/editor-features.md#title-as-an-expected-object-type
/// Metadata and configuration for uv.
struct CombinedOptions {
    #[serde(flatten)]
    options: SettingsOptions,
    #[serde(flatten)]
    workspace: WorkspaceOptions,
}

#[derive(clap::Args)]
pub(crate) struct Args {
    #[arg(long, default_value_t, value_enum)]
    pub(crate) mode: Mode,
}

pub(crate) fn main(args: &Args) -> Result<()> {
    let generator = schemars::generate::SchemaSettings::draft07().into_generator();
    let config = generator.into_root_schema_for::<CombinedOptions>();
    update(args, "uv.schema.json", &config, "generate-json-schema")
}

pub(crate) fn reports(args: &Args) -> Result<()> {
    for (command, description, report) in [
        (
            "pip-install",
            "Distributions added or removed by a pip installation, including planned changes in a dry run.",
            uv_pip_commands::pip_install_schema(),
        ),
        (
            "pip-sync",
            "Distributions added or removed to match the supplied requirements, including planned changes in a dry run.",
            uv_pip_commands::pip_install_schema(),
        ),
        (
            "pip-list",
            "Installed distributions and their versions, including available updates when requested.",
            uv_pip_commands::list::pip_list_schema(),
        ),
        (
            "tree",
            "The dependency graph projected for a script or workspace and the requested traversal.",
            uv_lock::TreeDisplay::json_schema(),
        ),
    ] {
        let mut value = report.to_value();
        value["description"] = json!(description);
        write_report(
            args,
            command,
            &format!("uv {} JSON report", command.replace('-', " ")),
            value,
        )?;
    }

    // A project command may resolve dependencies and acquire a managed interpreter.
    let python: &[&str] = &["download", "extract"];
    let lock = [python, &["resolve", "build", "checkout"]].concat();
    let sync = [lock.as_slice(), &["prepare", "install"]].concat();
    let audit = [lock.as_slice(), &["audit"]].concat();
    let commands = [
        (
            JsonlCommand::METADATA,
            sync.as_slice(),
            "The workspace dependency graph, selected packages and installed environment.",
            report_schemas::<uv_lock::Metadata>(),
        ),
        (
            JsonlCommand::LOCK,
            &lock,
            "Lockfile freshness, the reason for a stale lock and any changes made or planned.",
            uv_project_commands::lock_schemas(),
        ),
        (
            JsonlCommand::SYNC,
            &sync,
            "Changes made or planned for the project environment and lockfile.",
            uv_project_commands::sync::sync_schemas(),
        ),
        (
            JsonlCommand::VERSION,
            &sync,
            "The project version and any version change.",
            uv_project_commands::version::version_schemas(),
        ),
        (
            JsonlCommand::SELF_VERSION,
            &[],
            "The uv version and available build information.",
            report_schemas::<uv_cli::version::SelfVersionInfo>(),
        ),
        (
            JsonlCommand::AUDIT,
            &audit,
            "Security findings for the selected project dependencies.",
            uv_audit_operations::json::audit_schemas(),
        ),
        (
            JsonlCommand::TOOL_AUDIT,
            &["audit"],
            "Security findings for the selected installed tools.",
            uv_audit_operations::json::tool_audit_schemas(),
        ),
        (
            JsonlCommand::PIP_CHECK,
            &[],
            "Compatibility findings for the installed distributions and target interpreter.",
            uv_pip_commands::pip_check_schemas(),
        ),
        (
            JsonlCommand::TOOL_LIST,
            &["latest-version"],
            "Installed tools, their requirements, environments and commands.",
            uv_tool_commands::list::tool_list_schemas(),
        ),
        (
            JsonlCommand::PYTHON_LIST,
            &[],
            "Python installations and available downloads matching the request.",
            uv_python_commands::list::python_list_schemas(),
        ),
        (
            JsonlCommand::PYTHON_UPGRADE,
            python,
            "Per-request upgrade outcomes and changes to managed Python executables.",
            uv_python_commands::python_upgrade_schemas(),
        ),
    ];
    let mut all_phases = Vec::new();
    for (_, phases, _, _) in &commands {
        all_phases.extend_from_slice(phases);
    }
    all_phases.sort_unstable();
    all_phases.dedup();
    let mut progress = schema::<uv_command_support::progress::JsonlProgressEvent>().to_value();
    specialize_progress(&mut progress, &all_phases);
    write_report(args, "jsonl-progress", "uv JSONL progress record", progress)?;

    for (command, phases, description, (report, record)) in commands {
        let label = format!("uv {}", command.name);
        let name = match command.name {
            "workspace metadata" => "metadata".to_owned(),
            name => name.replace(' ', "-"),
        };
        let mut report = report.to_value();
        let mut record = record.to_value();
        specialize_result(&mut record, command, &report);
        specialize_progress(&mut record, phases);
        report["description"] = json!(description);
        let kind = if phases.is_empty() {
            "The terminal result"
        } else {
            "A progress update or terminal result"
        };
        record["description"] = json!(format!(
            "{kind} from {label}. The data field contains the command's JSON report when available."
        ));
        write_report(args, &name, &format!("{label} JSON report"), report)?;
        write_report(
            args,
            &format!("{name}.jsonl"),
            &format!("{label} JSONL record"),
            record,
        )?;
    }
    Ok(())
}

/// Keep the progress emitted by the operations this command can perform.
fn specialize_progress(record: &mut Value, phases: &[&str]) {
    if phases.is_empty() {
        record["oneOf"] = json!([{"$ref": "#/$defs/JsonlResult"}]);
    } else {
        // The standalone progress schema has the event at the root.
        let event = if record["$defs"].get("JsonlProgressEvent").is_some() {
            &mut record["$defs"]["JsonlProgressEvent"]
        } else {
            &mut *record
        };
        let variants = event["oneOf"].as_array_mut().expect("progress phases");
        variants.retain(|variant| {
            let phase = variant["properties"]["phase"]["const"]
                .as_str()
                .expect("progress phase");
            phases.contains(&phase)
        });
        assert_eq!(variants.len(), phases.len(), "unknown progress phase");
        for variant in variants {
            // Local archive extraction is reported by managed Python downloads.
            if variant["properties"]["phase"]["const"] == "extract" {
                variant["properties"]["subject"] = json!({
                    "type": "object", "properties": {"kind": {"const": "python"}}
                });
            }
        }

        // Package downloads occur during dependency resolution and installation.
        record["$defs"]["TransferSubject"]["oneOf"]
            .as_array_mut()
            .expect("transfer subjects")
            .retain(
                |variant| match variant["properties"]["kind"]["const"].as_str() {
                    Some("python") => true,
                    Some("package") => phases.contains(&"resolve"),
                    _ => false,
                },
            );
    }
    prune_definitions(record);
}

/// Keep only definitions reachable from the specialized record. A change to another
/// command's progress should have no effect on this schema's identifier.
fn prune_definitions(record: &mut Value) {
    let mut definitions = record["$defs"].take();
    let mut used = BTreeSet::new();
    let mut pending = vec![&*record];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                if let Some(name) = object
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|r| r.strip_prefix("#/$defs/"))
                    && used.insert(name.to_owned())
                {
                    pending.push(definitions.get(name).expect("referenced definition"));
                }
                pending.extend(object.values());
            }
            Value::Array(values) => pending.extend(values),
            _ => {}
        }
    }
    definitions
        .as_object_mut()
        .expect("schema definitions")
        .retain(|name, _| used.contains(name));
    record["$defs"] = definitions;
}

/// Narrow the common terminal record to this command and its completion semantics.
fn specialize_result(record: &mut Value, command: JsonlCommand, report: &Value) {
    let result = &mut record["$defs"]["JsonlResult"];
    result["properties"]["command"] = json!({"const":command.name});
    let completed = result["oneOf"]
        .as_array_mut()
        .and_then(|outcomes| {
            outcomes
                .iter_mut()
                .find(|o| o["properties"]["outcome"]["const"] == "completed")
        })
        .expect("a terminal record has a completed outcome");
    completed["properties"]["exit_code"] = json!({"const": 0});
    if !command.reports_findings {
        return;
    }

    let mut findings = completed.clone();
    findings["properties"]["exit_code"] = json!({"const": 1});
    let field = match command.name {
        "lock" => "status",
        "sync" => "dry_run",
        "pip check" => "diagnostics",
        "audit" => "vulnerabilities",
        "tool audit" => "tools",
        _ => unreachable!("missing schema for completed {} findings", command.name),
    };
    for (outcome, code, bound) in [(completed, 0, "maxItems"), (&mut findings, 1, "minItems")] {
        let mut constraint = report["properties"][field].clone();
        match field {
            // Both a stale lock and a preview can be reported by successful operations.
            "status" | "dry_run" if code == 0 => continue,
            "status" => {
                constraint["type"] = json!("object");
                constraint["properties"] = json!({"kind": {"const": "stale"}});
                constraint["required"] = json!(["kind"]);
            }
            "dry_run" => constraint["const"] = json!(true),
            "tools" => {
                let tool = json!({
                    "type": "object",
                    "properties": {"vulnerabilities": {"type": "array", (bound): code}},
                    "required": ["vulnerabilities"]
                });
                if code == 0 {
                    constraint["items"] = json!({"allOf": [constraint["items"], tool]});
                } else {
                    constraint["minItems"] = json!(1);
                    constraint["contains"] = tool;
                }
            }
            _ => constraint[bound] = json!(code),
        }
        let data = &mut outcome["properties"]["data"];
        data["type"] = json!("object");
        data["properties"] = json!({(field): constraint});
        data["required"] = json!([field]);
    }
    result["oneOf"]
        .as_array_mut()
        .expect("terminal records have outcomes")
        .push(findings);
}

fn write_report(args: &Args, name: &str, title: &str, mut schema: Value) -> Result<()> {
    let file = format!("reference/internals/{name}.schema.json");
    schema["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    schema["title"] = json!(title);
    let mut schema = Schema::try_from(schema)?;
    RecursiveTransform(normalize_report).transform(&mut schema);

    // The identifier covers the standalone schema, including its definitions and descriptions.
    let mut contents = schema.as_value().clone();
    contents.sort_all_objects();
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&contents)?));
    schema.insert(
        "$id".into(),
        json!(format!(
            "tag:astral.sh,2026:uv/schema/{name}/sha256/{digest}"
        )),
    );
    update(
        args,
        &format!("docs/{file}"),
        &schema,
        "generate-report-schemas",
    )
}

fn normalize_report(schema: &mut Schema) {
    // A tagged variant can add properties alongside a reference. Write the intersection
    // explicitly so type generators keep both the discriminator and the referenced fields.
    if schema.get("properties").is_some()
        && let Some(reference) = schema.remove("$ref")
    {
        let mut all = schema.remove("allOf").unwrap_or_else(|| json!([]));
        all.as_array_mut()
            .expect("allOf is an array")
            .push(json!({"$ref": reference}));
        schema.insert("allOf".into(), all);
    }

    // Rust integer formats have no standard meaning in JSON Schema. Express their ranges
    // with validation keywords, including the widest supported target for usize.
    let maximum = match schema.get("format").and_then(Value::as_str) {
        Some("uint8") => Some(u64::from(u8::MAX)),
        Some("uint16") => Some(u64::from(u16::MAX)),
        Some("uint32") => Some(u64::from(u32::MAX)),
        Some("uint" | "uint64") => Some(u64::MAX),
        _ => None,
    };
    if let Some(maximum) = maximum {
        schema.remove("format");
        if schema.get("maximum").is_none() {
            schema.insert("maximum".into(), json!(maximum));
        }
    }

    // In the serialization contract, an Option field that emits null is required.
    // Optional report properties omit missing values via skip_serializing_if.
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        for (name, value) in properties {
            if !required.iter().any(|item| item.as_str() == Some(name)) {
                omit_null(value);
            }
        }
    }
}

/// Unwrap the two nullable forms Schemars emits for Option.
fn omit_null(property: &mut Value) {
    if let Some(Value::Array(types)) = property.get_mut("type") {
        types.retain(|kind| kind != "null");
        if types.len() == 1 {
            property["type"] = types.remove(0);
        }
    }
    if let Some(Value::Array(variants)) = property.get_mut("anyOf") {
        variants.retain(|variant| variant["type"] != "null");
        if variants.len() == 1
            && let Value::Object(variant) = variants.remove(0)
            && let Value::Object(property) = property
        {
            property.remove("anyOf");
            property.extend(variant);
        }
    }
}

fn schema<T: JsonSchema>() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<T>()
}

fn update(args: &Args, filename: &str, schema: &schemars::Schema, generator: &str) -> Result<()> {
    let schema_string = generate(filename, schema)?;
    let schema_path = PathBuf::from(ROOT_DIR).join(filename);

    match args.mode {
        Mode::DryRun => {
            println!("{schema_string}");
        }
        Mode::Check => match fs_err::read_to_string(schema_path) {
            Ok(current) => {
                if current == schema_string {
                    println!("Up-to-date: {filename}");
                } else {
                    let comparison = StrComparison::new(&current, &schema_string);
                    bail!(
                        "`{filename}` changed, please run `cargo dev {generator}`:\n{comparison}"
                    );
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                bail!("`{filename}` not found, please run `cargo dev {generator}`");
            }
            Err(err) => {
                bail!("`{filename}` changed, please run `cargo dev {generator}`:\n{err}");
            }
        },
        Mode::Write => match fs_err::read_to_string(&schema_path) {
            Ok(current) => {
                if current == schema_string {
                    println!("Up-to-date: {filename}");
                } else {
                    println!("Updating: {filename}");
                    fs_err::write(schema_path, schema_string.as_bytes())?;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                println!("Updating: {filename}");
                fs_err::write(schema_path, schema_string.as_bytes())?;
            }
            Err(err) => {
                bail!("`{filename}` changed, please run `cargo dev {generator}`:\n{err}");
            }
        },
    }

    Ok(())
}

const REPLACEMENTS: &[(&str, &str)] = &[
    // Use the fully-resolved URL rather than the relative Markdown path.
    (
        "(../concepts/projects/dependencies.md)",
        "(https://docs.astral.sh/uv/concepts/projects/dependencies/)",
    ),
];

fn generate(filename: &str, schema: &schemars::Schema) -> Result<String> {
    let json = serde_json::to_string_pretty(schema)?;

    // Format with prettier
    let output = Command::new("npx")
        .args(["prettier@3.9.0", "--stdin-filepath", filename])
        .current_dir(ROOT_DIR)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("Failed to spawn prettier")?;

    std::io::Write::write_all(&mut output.stdin.as_ref().unwrap(), json.as_bytes())
        .context("Failed to write to prettier stdin")?;

    let output = output
        .wait_with_output()
        .context("Failed to run prettier")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("prettier failed: {stderr}");
    }

    let mut output = String::from_utf8(output.stdout).context("prettier output is not UTF-8")?;

    if filename != "uv.schema.json" {
        return Ok(output);
    }
    for (value, replacement) in REPLACEMENTS {
        assert_ne!(
            value, replacement,
            "`value` and `replacement` must be different, but both are `{value}`"
        );
        let before = &output;
        let after = output.replace(value, replacement);
        assert_ne!(*before, after, "Could not find `{value}` in the output");
        output = after;
    }

    Ok(output)
}
