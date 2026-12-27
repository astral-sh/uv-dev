use std::path::{Path, PathBuf};

use uv_fs::Simplified;
use uv_python_managed::ManagedPythonInstallation;
#[cfg(windows)]
use uv_trampoline_builder::{Launcher, LauncherKind};

/// The target of a Python executable in the bin directory.
pub(crate) enum BinLinkTarget {
    Path(PathBuf),
    #[cfg(unix)]
    File(same_file::Handle),
}

impl BinLinkTarget {
    /// Only a symlink or Python launcher with a resolvable target can be upgraded.
    pub(crate) fn for_install(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        if !path.is_symlink() {
            return None;
        }
        #[cfg(windows)]
        let path = Self::launcher_target(path)?;

        Some(Self::Path(path.simple_canonicalize().ok()?))
    }

    /// Uninstall also cleans up hard links on Unix and dangling Python launchers on Windows.
    pub(crate) fn for_uninstall(path: &Path) -> Option<Self> {
        cfg_select! {
            unix => Some(Self::File(same_file::Handle::from_path(path).ok()?)),
            windows => {
                let path = Self::launcher_target(path)?;
                Some(Self::Path(path.simple_canonicalize().unwrap_or(path)))
            }
        }
    }

    #[cfg(windows)]
    fn launcher_target(path: &Path) -> Option<PathBuf> {
        let launcher = Launcher::try_from_path(path).ok()??;
        match launcher.kind {
            LauncherKind::Python => Some(launcher.python_path),
            LauncherKind::Script => None,
        }
    }

    pub(crate) fn matches(&self, installation: &ManagedPythonInstallation) -> bool {
        let executable = installation.executable(false);
        match self {
            Self::Path(target) => {
                // The installation directory may itself traverse a symlink or junction.
                executable == *target
                    || executable
                        .simple_canonicalize()
                        .is_ok_and(|path| path == *target)
            }
            #[cfg(unix)]
            Self::File(target) => {
                same_file::Handle::from_path(executable).is_ok_and(|file| file == *target)
            }
        }
    }
}
