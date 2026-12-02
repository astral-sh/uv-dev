//! Select the terminal JSONL outcome after all steps of a command have run.

use std::error::Error;

use anyhow::Result;
use uv_audit::osv;
use uv_cli::{Cli, JsonlMode, options::ArgumentError};
use uv_client::{ErrorKind as ClientErrorKind, WrappedReqwestError};
use uv_command_support::report::{CommandFailure, FailureKind, JsonlResult, PendingReport};
use uv_command_support::{ExitStatus, Printer, UvError};
use uv_install_operations::Error as InstallError;
use uv_lock_operations::LockError;
use uv_resolve_operations::Error as ResolveError;

use uv_workspace::{WorkspaceError, WorkspaceErrorKind};

pub(crate) struct Stream {
    pub(crate) pending: PendingReport,
    mode: JsonlMode,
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
            mode: cli.jsonl_mode()?,
            printer: Printer::new(args.quiet, args.verbose, args.no_progress),
        })
    }

    pub(crate) fn finish(self, result: &Result<ExitStatus>) -> Result<()> {
        let Self {
            pending,
            mode,
            printer,
        } = self;
        let data = pending.into_data();
        let (status, failure) = match result {
            // Checks can complete with findings (e.g., incompatible packages or vulnerabilities).
            Ok(ExitStatus::Success) => (ExitStatus::Success, None),
            Ok(ExitStatus::Failure) if mode == JsonlMode::Check => (ExitStatus::Failure, None),
            Ok(status) => (*status, Some(FailureKind::CommandFailed.into())),
            Err(error) => {
                let (status, error) = classify(error);
                let finding = mode == JsonlMode::Check
                    && data.is_some()
                    && matches!(
                        error.kind,
                        FailureKind::LockfileOutOfDate | FailureKind::EnvironmentOutOfDate
                    );
                (status, (!finding).then_some(error))
            }
        };

        match (data, failure) {
            (Some(data), None) => JsonlResult::completed(status.code(), data).write(printer),
            (data, Some(error)) => JsonlResult::failed(status.code(), error, data).write(printer),
            (None, None) => {
                let missing = matches!(status, ExitStatus::Success);
                let code = if missing { ExitStatus::Error } else { status };
                JsonlResult::<()>::failed(code.code(), FailureKind::CommandFailed.into(), None)
                    .write(printer)?;
                if missing {
                    anyhow::bail!("Command completed without a result report");
                }
                Ok(())
            }
        }
    }
}

/// Select stable categories from typed causes. User-provided content, such as server
/// responses, stays in the command's diagnostic.
fn classify(error: &anyhow::Error) -> (ExitStatus, CommandFailure) {
    let (status, inner, fallback) = match error.downcast_ref::<UvError>() {
        Some(uv_error) => {
            let status = uv_error.exit_status();
            match uv_error {
                UvError::User(e) | UvError::Argument(e) => (status, e, FailureKind::InvalidRequest),
                UvError::Unexpected(e) => (status, e, FailureKind::CommandFailed),
            }
        }
        None if error.is::<ArgumentError>() => {
            (ExitStatus::Error, error, FailureKind::InvalidRequest)
        }
        None => (ExitStatus::Error, error, FailureKind::CommandFailed),
    };
    let failure = inner.chain().find_map(specific_failure).unwrap_or_else(|| {
        if inner.is::<InstallError>() {
            FailureKind::InstallationFailed.into()
        } else {
            fallback.into()
        }
    });
    (status, failure)
}

fn specific_failure(error: &(dyn Error + 'static)) -> Option<CommandFailure> {
    if matches!(
        error.downcast_ref::<ResolveError>(),
        Some(ResolveError::NoSolution { .. })
    ) || error.is::<uv_resolver::NoSolutionError>()
    {
        return Some(FailureKind::NoSolution.into());
    }
    if matches!(
        error.downcast_ref::<LockError>(),
        Some(
            LockError::LockMismatch { .. }
                | LockError::MissingLockfile(..)
                | LockError::LockWorkspaceMismatch(..)
                | LockError::LockFormat(..)
        )
    ) {
        return Some(FailureKind::LockfileOutOfDate.into());
    }
    if matches!(
        error.downcast_ref::<InstallError>(),
        Some(InstallError::OutdatedEnvironment(_))
    ) {
        return Some(FailureKind::EnvironmentOutOfDate.into());
    }

    if matches!(
        error
            .downcast_ref::<WorkspaceError>()
            .map(WorkspaceError::as_ref),
        Some(WorkspaceErrorKind::MissingPyprojectToml)
    ) {
        return Some(FailureKind::ProjectNotFound.into());
    }

    network_failure(error)
}

fn network_failure(error: &(dyn Error + 'static)) -> Option<CommandFailure> {
    // OSV's transparent wrappers forward their inner error's source, so the client
    // error itself may be absent from the chain.
    let request = match error.downcast_ref::<osv::Error>() {
        Some(osv::Error::MalformedRecord { .. }) => {
            return Some(FailureKind::InvalidResponse.into());
        }
        Some(osv::Error::Client(client)) => return network_failure(client),
        Some(osv::Error::ReqwestMiddleware(request)) => request,
        _ => {
            let kind = error
                .downcast_ref::<uv_client::Error>()
                .map(uv_client::Error::kind)
                .or_else(|| error.downcast_ref::<ClientErrorKind>());
            match kind {
                Some(ClientErrorKind::Offline(_)) => {
                    return Some(FailureKind::OfflineCacheMiss.into());
                }
                Some(ClientErrorKind::WrappedReqwestError(_, request)) => request,
                _ => error.downcast_ref::<WrappedReqwestError>()?,
            }
        }
    };
    if request.is_decode() {
        return Some(FailureKind::InvalidResponse.into());
    }
    Some(CommandFailure::network(
        request.status().map(|status| status.as_u16()),
    ))
}
