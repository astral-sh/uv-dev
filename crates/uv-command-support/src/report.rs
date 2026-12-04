//! Delivery of command reports and terminal JSONL records.

mod failure;
pub use failure::{CommandFailure, FailureKind};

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
#[derive(Serialize)]
pub struct ReportProducer {
    pub version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<&'static str>,
}

/// The final record of a JSONL stream.
#[derive(Serialize)]
#[serde(tag = "type", rename = "result")]
struct JsonlResult<T> {
    protocol_version: u8,
    command: &'static str,
    producer: ReportProducer,
    #[serde(flatten)]
    outcome: JsonlOutcome<T>,
}

/// A completed check can report findings through a nonzero exit code.
/// A failed command can still have a partial report.
#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum JsonlOutcome<T> {
    Completed {
        exit_code: u8,
        data: T,
    },
    Failed {
        exit_code: u8,
        error: CommandFailure,
        #[serde(skip_serializing_if = "Option::is_none")]
        data: Option<T>,
    },
}

impl<T: Serialize> JsonlOutcome<T> {
    pub fn failed(exit_code: u8, kind: FailureKind, data: Option<T>) -> Self {
        Self::Failed {
            exit_code,
            error: CommandFailure::new(kind),
            data,
        }
    }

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
