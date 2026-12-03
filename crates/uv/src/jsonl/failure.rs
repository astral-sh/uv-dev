//! Recover reportable details from the typed causes of a command error.

use std::error::Error;
use std::sync::Arc;

use uv_audit::osv;
use uv_client::{ErrorKind as ClientErrorKind, RequestFailureKind};
use uv_command_support::UvError;
use uv_command_support::report::{CommandFailure, FailureKind};
use uv_dispatch::BuildDispatchError;
use uv_distribution_types::Name;
use uv_environment_operations::EnvironmentError;
use uv_install_operations::Error as InstallError;
use uv_installer::PrepareError;
use uv_lock_operations::LockError;
use uv_project_commands::ProjectError;
use uv_python_discovery::{Error as PythonError, PythonSelectionError};
use uv_python_managed::downloads::{CatalogSource, Error as DownloadError};
use uv_resolve_operations::Error as ResolveError;
use uv_types::AnyErrorBuild;
use uv_workspace::{WorkspaceError, WorkspaceErrorKind};

/// Select stable categories from typed causes. User-provided content, such as server
/// responses, stays in the command's diagnostic.
pub(super) fn classify(error: &UvError) -> CommandFailure {
    let (inner, mut fallback) = match error {
        UvError::User(e) | UvError::Argument(e) => (e, FailureKind::InvalidRequest),
        UvError::Unexpected(e) => (e, FailureKind::CommandFailed),
    };
    let mut kind = None;
    let mut package = None;
    let mut origin = None;
    let error: &(dyn Error + 'static) = inner.as_ref();
    for cause in std::iter::successors(Some(error), |cause| report_source(*cause)) {
        kind = kind.or_else(|| specific_failure(cause));
        // A nested failure may identify a more specific package, e.g. a build dependency.
        package = affected_package(cause).or(package);
        origin = request_origin(cause).or(origin);
        if cause.is::<InstallError>() {
            fallback = FailureKind::InstallationFailed;
        }
        match cause.downcast_ref::<uv_distribution::Error>() {
            Some(uv_distribution::Error::Git(_)) => fallback = FailureKind::GitError,
            Some(uv_distribution::Error::Build(_)) => fallback = FailureKind::BuildFailed,
            _ => {}
        }
    }
    CommandFailure::new(kind.unwrap_or(fallback), package, origin)
}

fn affected_package(error: &(dyn Error + 'static)) -> Option<String> {
    if let Some(uv_requirements::Error::Dist(_, dist, ..)) = error.downcast_ref() {
        return Some(dist.name().to_string());
    }
    if let Some(uv_resolver::ResolveError::Dist(_, dist, ..)) = error.downcast_ref() {
        return Some(dist.name().to_string());
    }
    match error.downcast_ref::<PrepareError>() {
        Some(PrepareError::Dist(_, dist, ..)) => return Some(dist.name().to_string()),
        Some(
            PrepareError::NoBuild(name)
            | PrepareError::NoBinary(name)
            | PrepareError::CyclicBuildDependency(name),
        ) => return Some(name.to_string()),
        _ => {}
    }
    error
        .downcast_ref::<uv_client::Error>()?
        .package()
        .map(ToString::to_string)
}

fn request_origin(error: &(dyn Error + 'static)) -> Option<String> {
    if let Some(osv::Error::InvalidBatchResponse { url, .. }) = error.downcast_ref() {
        return url.as_url().http_origin();
    }
    if let Some(
        DownloadError::InvalidPythonDownloadsJSON(CatalogSource::Http(url), _)
        | DownloadError::UnsupportedPythonDownloadsJSON(CatalogSource::Http(url)),
    ) = error.downcast_ref()
    {
        return url.as_url().http_origin();
    }
    if let Some(DownloadError::ExtractError { url, .. }) = error.downcast_ref() {
        return url.as_ref()?.as_url().http_origin();
    }
    if let Some(uv_distribution::Error::ReadWheelResponse { url, .. }) = error.downcast_ref() {
        return url.as_url().http_origin();
    }
    uv_client::request_origin(error)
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
        uv_distribution::Error::Build(inner) => inner,
        BuildDispatchError::Prepare(inner) => inner,
        BuildDispatchError::Resolve(inner) => inner,
        BuildDispatchError::Lookahead(inner) => inner,
        BuildDispatchError::BuildFrontend(inner) => inner,
        ProjectError::Workspace(inner) | ProjectError::MissingProjectVersion(inner) => inner,
        ProjectError::Environment(inner) => inner,
        ProjectError::Lock(inner) => inner,
        LockError::PythonSelection(inner) => inner.as_ref(),
        LockError::Resolve(inner) => inner.as_ref(),
        LockError::Workspace(inner) => inner,
        InstallError::Prepare(inner) => inner,
        ResolveError::Requirements(inner) => inner,
        uv_requirements::Error::Distribution(inner) => inner.as_ref(),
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
    if let Some(build) = error.downcast_ref::<AnyErrorBuild>() {
        return Some(&**build);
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
