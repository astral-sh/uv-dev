//! Commands for discovering and managing Python installations.

pub mod dir;
pub mod find;
pub mod install;
pub mod list;
pub mod pin;
pub mod uninstall;
pub mod update_shell;
mod upgrade_report;
#[cfg(feature = "schemars")]
pub use upgrade_report::python_upgrade_schemas;

#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum ChangeEventKind {
    /// The Python version was uninstalled.
    Removed,
    /// The Python version was installed.
    Added,
    /// The Python version was reinstalled.
    Reinstalled,
}

#[derive(Debug)]
pub(crate) struct ChangeEvent {
    key: uv_python_types::PythonInstallationKey,
    kind: ChangeEventKind,
}

/// A Python installation key and its version and platform components.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Eq, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "schemars", schemars(rename = "Python{Location}"))]
struct PythonReport<Location> {
    /// Canonical installation key, shared across builds of the same interpreter.
    key: String,
    /// Python version, including any pre-release suffix.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    version: uv_pep440::Version,
    version_parts: PythonVersionParts,
    #[serde(flatten)]
    location: Location,
    /// Operating system of the interpreter.
    os: String,
    /// Interpreter build variant, such as `freethreaded`.
    variant: String,
    /// Implementation name, such as `cpython`.
    implementation: String,
    /// Target architecture of the interpreter.
    arch: String,
    /// Target C library (`none` where inapplicable).
    libc: String,
}

impl<Location> PythonReport<Location> {
    fn new(key: &uv_python_types::PythonInstallationKey, location: Location) -> Self {
        let version = key.version();
        Self {
            key: key.to_string(),
            version: version.version().clone(),
            version_parts: PythonVersionParts {
                major: version.major(),
                minor: version.minor(),
                patch: version.patch().unwrap_or_default(),
            },
            location,
            os: key.os().to_string(),
            variant: key.variant().to_string(),
            implementation: key.implementation().to_string(),
            arch: key.arch().to_string(),
            libc: key.libc().to_string(),
        }
    }
}

/// Numeric release components of the Python version.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Eq, PartialEq, serde::Serialize)]
struct PythonVersionParts {
    major: u8,
    minor: u8,
    patch: u8,
}
