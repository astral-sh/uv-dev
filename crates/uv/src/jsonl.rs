//! Select the terminal JSONL outcome after all steps of a command have run.

mod failure;

use anyhow::Result;
use uv_cli::{Cli, JsonlCommand};
use uv_command_support::report::{FailureKind, JsonlOutcome, PendingReport, ReportProducer};
use uv_command_support::{ExitStatus, Printer, UvError};

pub(crate) struct Stream {
    pub(crate) pending: PendingReport,
    command: JsonlCommand,
    printer: Printer,
}

impl Stream {
    /// Start a stream as soon as the output format is known, before setup can fail.
    pub(crate) fn for_command(cli: &Cli) -> Option<Self> {
        let args = &cli.top_level.global_args;
        if args.show_settings {
            return None;
        }
        Some(Self {
            pending: PendingReport::default(),
            command: cli.jsonl_command()?,
            printer: Printer::new(args.quiet, args.verbose, args.no_progress),
        })
    }

    pub(crate) fn finish(self, result: &Result<ExitStatus, UvError>) -> Result<()> {
        let Self {
            pending,
            command,
            printer,
        } = self;
        let data = pending.into_data();
        let (status, failure) = match result {
            // Checks can complete with findings (e.g., incompatible packages or vulnerabilities).
            Ok(ExitStatus::Success) => (ExitStatus::Success, None),
            Ok(ExitStatus::Failure) if command.reports_findings => (ExitStatus::Failure, None),
            Ok(status) => (*status, Some(FailureKind::CommandFailed)),
            Err(error) => {
                let status = error.exit_status();
                let kind = failure::classify(error);
                let finding = command.reports_findings
                    && data.is_some()
                    && matches!(
                        kind,
                        FailureKind::LockfileOutOfDate | FailureKind::EnvironmentOutOfDate
                    );
                (status, (!finding).then_some(kind))
            }
        };

        let missing = matches!(status, ExitStatus::Success) && data.is_none();
        let exit_code = if missing { ExitStatus::Error } else { status }.code();
        let outcome = match (data, failure) {
            (Some(data), None) => JsonlOutcome::Completed { exit_code, data },
            (data, kind) => {
                JsonlOutcome::failed(exit_code, kind.unwrap_or(FailureKind::CommandFailed), data)
            }
        };
        outcome.write(
            printer,
            command.name,
            ReportProducer {
                version: uv_version::version(),
                commit: uv_cli::version::commit_hash(),
            },
        )?;
        if missing {
            anyhow::bail!("Command completed without a result report");
        }
        Ok(())
    }
}
