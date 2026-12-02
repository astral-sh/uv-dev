//! Delivery of command reports and terminal JSONL records.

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

/// A stable category for a failed command. Detailed diagnostics are written to stderr.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "kebab-case"
)]
pub enum FailureKind {
    NoSolution,
    HttpError { http_status: u16 },
    NetworkError,
    InvalidResponse,
    ProjectNotFound,
    OfflineCacheMiss,
    LockfileOutOfDate,
    EnvironmentOutOfDate,
    InstallationFailed,
    InvalidRequest,
    CommandFailed,
}

impl FailureKind {
    const fn message(self) -> &'static str {
        match self {
            Self::NoSolution => "No solution found when resolving dependencies",
            Self::HttpError { .. } => "The server returned an HTTP error",
            Self::NetworkError => "A network request failed",
            Self::InvalidResponse => "The server returned an invalid response",
            Self::ProjectNotFound => "No project was found",
            Self::OfflineCacheMiss => "Required data is unavailable in the offline cache",
            Self::LockfileOutOfDate => "The lockfile is missing or needs changes",
            Self::EnvironmentOutOfDate => "The environment needs changes",
            Self::InstallationFailed => "Package installation failed",
            Self::InvalidRequest => "The request could not be satisfied",
            Self::CommandFailed => "The command could not complete",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct CommandFailure {
    #[serde(flatten)]
    pub kind: FailureKind,
    message: &'static str,
}

impl From<FailureKind> for CommandFailure {
    fn from(kind: FailureKind) -> Self {
        Self {
            kind,
            message: kind.message(),
        }
    }
}

impl CommandFailure {
    pub fn network(status: Option<u16>) -> Self {
        match status {
            Some(status) => Self::from(FailureKind::HttpError {
                http_status: status,
            }),
            None => Self::from(FailureKind::NetworkError),
        }
    }
}

/// The final record of a JSONL stream. A completed check can report findings
/// through a nonzero exit code. A failed command can still have a partial report.
#[derive(Serialize)]
#[serde(tag = "type", rename = "result", rename_all = "kebab-case")]
pub struct JsonlResult<T> {
    protocol_version: u8,
    #[serde(flatten)]
    outcome: JsonlOutcome<T>,
}

#[derive(Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "kebab-case",
    rename_all_fields = "kebab-case"
)]
enum JsonlOutcome<T> {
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

impl<T: Serialize> JsonlResult<T> {
    pub fn completed(exit_code: u8, data: T) -> Self {
        Self {
            protocol_version: 1,
            outcome: JsonlOutcome::Completed { exit_code, data },
        }
    }

    pub fn failed(exit_code: u8, error: CommandFailure, data: Option<T>) -> Self {
        Self {
            protocol_version: 1,
            outcome: JsonlOutcome::Failed {
                exit_code,
                error,
                data,
            },
        }
    }

    pub fn write(self, printer: Printer) -> anyhow::Result<()> {
        printer.write_json(&serde_json::to_string(&self)?)?;
        Ok(())
    }
}
