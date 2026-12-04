use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use uv_fs::Simplified;
use uv_python_interpreter::{Interpreter, PythonEnvironment};
pub use uv_python_managed::UpgradePolicy;

pub use virtualenv::{ClearNonVirtualenv, OnExisting, RemovalReason, Seed};

mod activator;
mod batch;
mod virtualenv;

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(
        "Could not find a suitable Python executable for the virtual environment based on the interpreter: {0}"
    )]
    NotFound(String),
    #[error(transparent)]
    Python(#[from] uv_python_managed::Error),
    #[error("A {name} already exists at: {}", path.user_display())]
    Exists {
        /// The type of environment (e.g., "virtual environment" or "directory").
        name: &'static str,
        /// The path to the existing environment.
        path: PathBuf,
    },
    #[error("uv will not clear a directory that is not a virtual environment")]
    ClearNonVirtualenv {
        /// The non-virtual environment directory that would have been cleared.
        path: PathBuf,
    },
    #[error("Virtual environment path is not valid UTF-8: {}", path.user_display())]
    NonUtf8Path {
        /// The non-UTF-8 virtual environment path.
        path: PathBuf,
    },
    #[error("Virtual environment {field} contains a control character (U+{code:04X})")]
    ControlCharacter { field: &'static str, code: u32 },
}

impl uv_errors::Hinted for Error {
    fn hints(&self) -> uv_errors::Hints<'_> {
        match self {
            Self::Exists { name, .. } => uv_errors::Hints::from(format!(
                "Use the `--clear` flag or set `UV_VENV_CLEAR=1` to replace the existing {name}",
            )),
            Self::ClearNonVirtualenv { .. } => uv_errors::Hints::from(
                "Use the `--force` flag to remove the existing directory anyway",
            ),
            _ => uv_errors::Hints::none(),
        }
    }
}

/// Resolve the absolute path and check both activation script inputs before
/// printing the path or removing an existing environment.
pub fn validate_venv(location: &Path, prompt: Option<&str>) -> Result<PathBuf, Error> {
    let absolute = std::path::absolute(location)?;
    for (field, value) in [
        // Windows resolves parent components, but we also display the path as supplied.
        #[cfg(windows)]
        ("path", location.to_string_lossy().as_ref()),
        ("path", absolute.to_string_lossy().as_ref()),
        ("prompt", prompt.unwrap_or_default()),
    ] {
        if let Some(character) = value.chars().find(|c| c.is_control()) {
            return Err(Error::ControlCharacter {
                field,
                code: u32::from(character),
            });
        }
    }
    Ok(absolute)
}

/// Create a virtualenv.
pub fn create_venv(
    location: &Path,
    interpreter: Interpreter,
    prompt: Option<String>,
    system_site_packages: bool,
    on_existing: OnExisting,
    relocatable: bool,
    seed: Seed,
    upgrade_policy: UpgradePolicy,
) -> Result<PythonEnvironment, Error> {
    // Create the virtualenv at the given location.
    let virtualenv = virtualenv::create(
        location,
        &interpreter,
        prompt,
        system_site_packages,
        on_existing,
        relocatable,
        seed,
        upgrade_policy,
    )?;

    // Create the corresponding `PythonEnvironment`.
    let interpreter = interpreter.with_virtualenv(virtualenv);
    Ok(PythonEnvironment::from_interpreter(interpreter))
}
