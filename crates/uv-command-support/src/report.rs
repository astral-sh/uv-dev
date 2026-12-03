//! Delivery of command reports and terminal JSONL records.

mod failure;
pub use failure::{
    CommandFailure, FailureKind, InputDocument, InstallationFailureReason, InvalidRequestReason,
};

use std::sync::OnceLock;

use serde::Serialize;
use serde_json::value::RawValue;

use crate::Printer;

/// Writes a report directly for JSON or holds it until the command returns for JSONL.
/// A command can produce a payload before a later step fails.
#[derive(Clone, Copy)]
pub struct ReportWriter<'a> {
    printer: Printer,
    pending: Option<&'a PendingReport>,
}

impl<'a> ReportWriter<'a> {
    pub fn new(printer: Printer, pending: Option<&'a PendingReport>) -> Self {
        Self { printer, pending }
    }

    pub fn printer(self) -> Printer {
        self.printer
    }

    pub fn write<T: Serialize>(self, data: &T) -> anyhow::Result<()> {
        if let Some(pending) = self.pending {
            pending.record(data)
        } else {
            self.printer
                .write_json(&serde_json::to_string_pretty(data)?)?;
            Ok(())
        }
    }
}

/// Per-invocation storage for one command payload. The raw value retains field order
/// and lets the terminal serializer embed the payload without parsing it again.
#[derive(Default)]
pub struct PendingReport(OnceLock<Box<RawValue>>);

impl PendingReport {
    fn record<T: Serialize>(&self, data: &T) -> anyhow::Result<()> {
        self.0
            .set(serde_json::value::to_raw_value(data)?)
            .map_err(|_| anyhow::anyhow!("Command produced multiple result reports"))
    }

    pub fn into_data(self) -> Option<Box<RawValue>> {
        self.0.into_inner()
    }
}

/// Identifies the build of uv that serialized the payload.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[derive(Serialize)]
pub struct ReportProducer {
    /// Version reported by this build of uv.
    #[cfg_attr(feature = "schemars", schemars(length(min = 1)))]
    pub version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "schemars",
        schemars(regex(pattern = "^([0-9a-f]{40}|[0-9a-f]{64})$"))
    )]
    pub commit: Option<&'static str>,
}

/// The final record of a JSONL stream.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false), extend("type" = "object")))]
#[cfg_attr(feature = "schemars", schemars(rename = "JsonlResult", transform = result_tag))]
#[derive(Serialize)]
#[serde(tag = "type", rename = "result")]
struct JsonlResult<T> {
    /// Version of the JSONL stream protocol.
    #[cfg_attr(feature = "schemars", schemars(extend("const" = 1)))]
    protocol_version: u8,
    command: &'static str,
    producer: ReportProducer,
    #[serde(flatten)]
    outcome: JsonlOutcome<T>,
}

/// A completed check can report findings through a nonzero exit code.
/// A failed command can still have a partial report.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum JsonlOutcome<T> {
    Completed {
        exit_code: u8,
        data: T,
    },
    Failed {
        #[cfg_attr(feature = "schemars", schemars(range(min = 1, max = 2)))]
        exit_code: u8,
        error: CommandFailure,
        #[serde(skip_serializing_if = "Option::is_none")]
        data: Option<T>,
    },
}

impl<T: Serialize> JsonlOutcome<T> {
    pub fn write(
        self,
        printer: Printer,
        command: &'static str,
        producer: ReportProducer,
    ) -> anyhow::Result<()> {
        printer.write_json(&serde_json::to_string(&JsonlResult {
            protocol_version: 1,
            command,
            producer,
            outcome: self,
        })?)?;
        Ok(())
    }
}

/// Schemars models enum tags but omits the field from a struct with a Serde tag.
#[cfg(feature = "schemars")]
fn result_tag(schema: &mut schemars::Schema) {
    let schema = schema.as_object_mut().expect("the result is an object");
    schema["properties"]["type"] = serde_json::json!({"const":"result"});
    schema["required"]
        .as_array_mut()
        .expect("the protocol version is required")
        .push("type".into());
}

/// Generate standalone schemas for a command's JSON report and its JSONL records.
#[cfg(feature = "schemars")]
pub fn report_schemas<T: schemars::JsonSchema>() -> (schemars::Schema, schemars::Schema) {
    use crate::progress::JsonlProgressEvent;
    let settings = schemars::generate::SchemaSettings::draft2020_12().for_serialize();
    let report = settings
        .clone()
        .into_generator()
        .into_root_schema_for::<T>();
    let mut generator = settings.into_generator();
    let record = schemars::json_schema!({
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "oneOf":[generator.subschema_for::<JsonlProgressEvent>(), generator.subschema_for::<JsonlResult<T>>()],
        "$defs":generator.take_definitions(true)
    });
    (report, record)
}
