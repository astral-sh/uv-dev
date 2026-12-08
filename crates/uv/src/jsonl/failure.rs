//! Recover reportable details from the typed causes of a command error.

use std::error::Error;
use std::sync::Arc;

use uv_audit::osv;
use uv_client::{ErrorKind as ClientErrorKind, RequestFailureKind};
use uv_command_support::UvError;
use uv_command_support::report::FailureKind;
use uv_environment_operations::EnvironmentError;
use uv_install_operations::Error as InstallError;
use uv_lock_operations::LockError;
use uv_project_commands::ProjectError;
use uv_python_discovery::{Error as PythonError, PythonSelectionError};
use uv_python_managed::downloads::{CatalogSource, Error as DownloadError};
use uv_resolve_operations::Error as ResolveError;
use uv_workspace::{WorkspaceError, WorkspaceErrorKind};

/// Select stable categories from typed causes. User-provided content, such as server
/// responses, stays in the command's diagnostic.
pub(super) fn classify(error: &UvError) -> FailureKind {
    let (inner, mut fallback) = match error {
        UvError::User(e) | UvError::Argument(e) => (e, FailureKind::InvalidRequest),
        UvError::Unexpected(e) => (e, FailureKind::CommandFailed),
    };
    let error: &(dyn Error + 'static) = inner.as_ref();
    for cause in std::iter::successors(Some(error), |cause| report_source(*cause)) {
        if let Some(kind) = specific_failure(cause) {
            return kind;
        }
        if cause.is::<InstallError>() {
            fallback = FailureKind::InstallationFailed;
        }
    }
    fallback
}

/// Include typed causes that transparent errors skip when forwarding `Error::source`.
fn report_source<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a (dyn Error + 'static)> {
    macro_rules! sources {
        ($($wrapper:pat => $inner:expr),+ $(,)?) => {
            $(
                if let Some($wrapper) = error.downcast_ref() {
                    return Some($inner);
                }
            )+
        };
    }
    sources! {
        ProjectError::Workspace(inner) | ProjectError::MissingProjectVersion(inner) => inner,
        ProjectError::Environment(inner) => inner,
        ProjectError::Lock(inner) => inner,
        LockError::PythonSelection(inner) => inner.as_ref(),
        LockError::Resolve(inner) => inner.as_ref(),
        LockError::Workspace(inner) => inner,
        EnvironmentError::Python(inner) => inner.as_ref(),
        EnvironmentError::PythonSelection(inner) => inner.as_ref(),
        EnvironmentError::Client(inner) => inner,
        EnvironmentError::Lock(inner) => inner,
        EnvironmentError::Resolve(inner) => inner.as_ref(),
        EnvironmentError::Install(inner) => inner.as_ref(),
        EnvironmentError::Workspace(inner) => inner,
        PythonSelectionError::Python(inner) => inner,
        PythonError::ManagedPython(inner) => inner,
        PythonError::Download(inner) => inner,
        uv_python_managed::Error::Download(inner) => inner,
        DownloadError::Io(inner) => inner,
        DownloadError::NetworkErrorWithRetries { err, .. } => err.as_ref(),
        DownloadError::FetchingPythonDownloadsJSONError(_, inner) => inner.as_ref(),
        DownloadError::RemotePythonDownloadsJSONClient(inner) => inner.as_ref(),
        ResolveError::NoSolution { source, .. } => source.as_ref(),
        ResolveError::Resolve(inner) => inner,
        uv_resolver::ResolveError::NoSolution(inner) => inner.as_ref(),
        uv_resolver::ResolveError::Dependencies(inner, ..) => inner.as_ref(),
        uv_resolver::ResolveError::Client(inner) => inner,
        uv_resolver::ResolveError::Distribution(inner) => inner,
        uv_distribution::Error::Client(inner) => inner,
        uv_distribution::Error::Reqwest(inner) => inner,
        osv::Error::Client(inner) => inner,
        osv::Error::ReqwestMiddleware(inner) => inner,
    }
    if let Some(error) = error.downcast_ref::<uv_client::Error>() {
        return Some(error.kind());
    }
    // Preparation and resolution expose boxed and shared distribution errors, respectively.
    if let Some(error) = error.downcast_ref::<Box<uv_distribution::Error>>() {
        return Some(error.as_ref());
    }
    if let Some(error) = error.downcast_ref::<Arc<uv_distribution::Error>>() {
        return Some(error.as_ref());
    }
    error.source()
}

fn specific_failure(error: &(dyn Error + 'static)) -> Option<FailureKind> {
    if matches!(
        error.downcast_ref::<uv_settings::Error>(),
        Some(uv_settings::Error::InvalidEnvironmentVariable(_))
    ) {
        return Some(FailureKind::InvalidRequest);
    }
    if error.is::<uv_resolver::NoSolutionError>() {
        return Some(FailureKind::NoSolution);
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
        return Some(FailureKind::LockfileOutOfDate);
    }
    if matches!(
        error.downcast_ref::<InstallError>(),
        Some(InstallError::OutdatedEnvironment(_))
    ) {
        return Some(FailureKind::EnvironmentOutOfDate);
    }

    if matches!(
        error
            .downcast_ref::<WorkspaceError>()
            .map(WorkspaceError::as_ref),
        Some(WorkspaceErrorKind::MissingPyprojectToml)
    ) {
        return Some(FailureKind::ProjectNotFound);
    }

    if let Some(osv::Error::InvalidBatchResponse { .. }) = error.downcast_ref() {
        return Some(FailureKind::InvalidResponse);
    }
    if matches!(
        error.downcast_ref::<DownloadError>(),
        Some(
            DownloadError::InvalidPythonDownloadsJSON(CatalogSource::Http(_), _)
                | DownloadError::UnsupportedPythonDownloadsJSON(CatalogSource::Http(_))
        )
    ) {
        return Some(FailureKind::InvalidResponse);
    }
    match error.downcast_ref::<ClientErrorKind>() {
        Some(ClientErrorKind::BadJson { url, .. } | ClientErrorKind::BadHtml { url, .. })
            if matches!(url.as_url().scheme(), "http" | "https") =>
        {
            return Some(FailureKind::InvalidResponse);
        }
        Some(
            ClientErrorKind::MissingContentType(_)
            | ClientErrorKind::InvalidContentTypeHeader(_, _)
            | ClientErrorKind::UnsupportedMediaType(_, _),
        ) => return Some(FailureKind::InvalidResponse),
        Some(ClientErrorKind::Offline(_)) => return Some(FailureKind::OfflineCacheMiss),
        _ => {}
    }

    Some(match RequestFailureKind::from_error(error)? {
        RequestFailureKind::HttpStatus(status) => FailureKind::HttpError {
            http_status: status.as_u16(),
        },
        RequestFailureKind::InvalidResponse => FailureKind::InvalidResponse,
        RequestFailureKind::Network => FailureKind::NetworkError,
    })
}
