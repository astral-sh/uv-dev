use std::io;
#[cfg(windows)]
use std::os::windows::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tempfile::TempDir;

use uv_configuration::BuildIsolation;
use uv_fs::Simplified;
use uv_fs::link::LinkMode;
use uv_python_interpreter::PythonEnvironment;
use uv_settings::{InstallerSettingsRef, ResolverInstallerSettings};
use uv_warnings::warn_user;

/// Changes to a tool and its exported launchers. Dropping an uncommitted
/// transaction restores the files displaced by the install.
#[derive(Default)]
#[must_use]
pub(super) struct ToolTransaction {
    environment: Option<PathBuf>,
    previous: Option<Backup>,
    displaced: Vec<Backup>,
    installed: Vec<PathBuf>,
}

impl ToolTransaction {
    /// Make room for a new environment at its final path. Installed scripts
    /// embed that path in their shebangs.
    pub(super) fn replace(path: &Path) -> Result<Self> {
        let previous = match fs_err::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() || metadata.is_symlink() => {
                Some(Backup::move_aside(path)?)
            }
            Ok(_) => bail!("Expected a tool environment at `{}`", path.user_display()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        Ok(Self {
            environment: Some(path.to_path_buf()),
            previous,
            displaced: Vec::new(),
            installed: Vec::new(),
        })
    }

    /// Run non-isolated metadata hooks in a private copy at the tool's final
    /// path. A hook can write through package links into the shared cache.
    pub(super) fn prepare_shared_builds(
        &mut self,
        environment: &PythonEnvironment,
        isolation: &BuildIsolation,
    ) -> Result<()> {
        match isolation {
            BuildIsolation::Isolate => return Ok(()),
            BuildIsolation::Shared | BuildIsolation::SharedPackage(_) => {}
        }

        let path = fs_err::canonicalize(environment.root())?;
        let python = fs_err::canonicalize(environment.python_executable())?;
        let previous = Backup::new(&path)?;
        let working = previous.directory.path().join("working");
        copy_environment(&path, &working, Some(&python))
            .context("Failed to copy tool environment for shared builds")?;

        fs_err::rename(&path, previous.saved())?;
        self.environment = Some(path.clone());
        self.previous = Some(previous);
        fs_err::rename(working, path)?;
        Ok(())
    }

    /// Wheels installed before a shared build must also be private. Linking
    /// them from the cache can reconnect the build to the saved environment.
    pub(super) fn installer_settings<'a>(
        &self,
        settings: &'a ResolverInstallerSettings,
    ) -> InstallerSettingsRef<'a> {
        let mut installer = InstallerSettingsRef::from(settings);
        if self.previous.is_some() {
            match installer.build_isolation {
                BuildIsolation::Isolate => {}
                BuildIsolation::Shared | BuildIsolation::SharedPackage(_) => {
                    installer.link_mode = LinkMode::Copy;
                }
            }
        }
        installer
    }

    /// Save the environment before updating it in place. A replacement or
    /// shared build already has the original environment set aside.
    pub(super) fn backup_environment(&mut self, path: &Path) -> Result<()> {
        if self.environment.is_some() {
            return Ok(());
        }
        let path = fs_err::canonicalize(path)?;
        let previous = Backup::new(&path)?;
        copy_environment(&path, &previous.saved(), None)
            .context("Failed to back up tool environment")?;
        self.environment = Some(path);
        self.previous = Some(previous);
        Ok(())
    }

    pub(super) fn previous_environment(&self) -> Option<PathBuf> {
        self.previous.as_ref().map(Backup::saved)
    }

    /// An install can change exports or options without changing any packages.
    /// Save just the metadata when there is no environment to roll back.
    pub(super) fn save_metadata(&mut self, directory: &Path) -> Result<()> {
        if self.environment.is_some() {
            return Ok(());
        }
        for filename in ["uv.lock", "uv-receipt.toml"] {
            let path = directory.join(filename);
            if path.try_exists()? {
                let backup = Backup::new(&path)?;
                fs_err::copy(&path, backup.saved())?;
                self.displaced.push(backup);
            } else {
                self.installed.push(path);
            }
        }
        Ok(())
    }

    /// Move a launcher aside without following the link, even if it is dangling.
    pub(super) fn displace(&mut self, path: &Path) -> Result<()> {
        let metadata = match fs_err::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        if !(metadata.is_file() || metadata.is_symlink()) {
            bail!("Cannot replace executable at `{}`", path.user_display());
        }
        self.displaced.push(Backup::move_aside(path)?);
        Ok(())
    }

    /// Create a launcher exclusively. Another command may resolve to the
    /// same destination on a case-insensitive filesystem.
    pub(super) fn publish(&mut self, source: &Path, target: &Path) -> Result<()> {
        #[cfg(unix)]
        fs_err::os::unix::fs::symlink(source, target)?;
        #[cfg(windows)]
        {
            let directory = target.parent().context("Missing launcher directory")?;
            let file = tempfile::NamedTempFile::new_in(directory)?;
            fs_err::copy(source, file.path())?;
            file.persist_noclobber(target)?;
        }
        self.installed.push(target.to_path_buf());
        Ok(())
    }

    /// Discard the backups once both launchers and metadata are installed.
    pub(super) fn commit(mut self) {
        self.environment = None;
        self.previous = None;
        self.installed.clear();
        #[cfg(windows)]
        for backup in &self.displaced {
            // Windows allows renaming the running executable but cannot unlink it.
            if backup.running
                && let Err(err) = self_replace::self_delete_at(backup.saved())
            {
                warn_user!("Failed to clean up the old executable: {err}");
            }
        }
        self.displaced.clear();
    }
}

impl Drop for ToolTransaction {
    fn drop(&mut self) {
        for path in &self.installed {
            if let Err(err) = fs_err::remove_file(path)
                && err.kind() != io::ErrorKind::NotFound
            {
                warn_user!("Failed to remove `{}`: {err}", path.user_display());
            }
        }
        for backup in self.displaced.drain(..) {
            backup.restore();
        }
        if let Some(backup) = self.previous.take() {
            // Move the partial installation aside so an error deleting one of
            // its files cannot prevent restoring the previous environment.
            let _ = fs_err::rename(&backup.path, backup.directory.path().join("partial"));
            backup.restore();
        } else if let Some(path) = &self.environment
            && let Err(err) = uv_fs::remove_virtualenv(path)
            && err.kind() != io::ErrorKind::NotFound
        {
            warn_user!(
                "Failed to remove environment `{}`: {err}",
                path.user_display()
            );
        }
    }
}

/// A sibling directory keeps renames on the same filesystem.
struct Backup {
    path: PathBuf,
    directory: TempDir,
    #[cfg(windows)]
    running: bool,
}

impl Backup {
    fn new(path: &Path) -> Result<Self> {
        let parent = path.parent().context("Missing backup directory")?;
        let directory = tempfile::Builder::new()
            .prefix("uv-backup-")
            .tempdir_in(parent)?;
        Ok(Self {
            path: path.to_path_buf(),
            directory,
            #[cfg(windows)]
            running: std::env::current_exe().is_ok_and(|exe| exe == path),
        })
    }

    fn saved(&self) -> PathBuf {
        self.directory.path().join("original")
    }

    fn move_aside(path: &Path) -> Result<Self> {
        let backup = Self::new(path)?;
        fs_err::rename(path, backup.saved())?;
        Ok(backup)
    }

    fn restore(self) {
        let saved = self.saved();
        if let Err(err) = fs_err::rename(&saved, &self.path) {
            // Leave the original available for manual recovery.
            let _ = self.directory.keep();
            warn_user!(
                "Could not restore `{}` from `{}`: {err}",
                self.path.user_display(),
                saved.user_display()
            );
        }
    }
}

fn copy_environment(source: &Path, target: &Path, python: Option<&Path>) -> io::Result<()> {
    fs_err::create_dir(target)?;
    for entry in fs_err::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let destination = target.join(entry.file_name());
        if kind.is_symlink() {
            let link = fs_err::read_link(entry.path())?;
            // Package files can be absolute links into the cache, even outside
            // site-packages (e.g., wheel scripts). Make them private to the
            // build but keep the interpreter and relative venv links intact.
            if let Some(python) = python
                && link.is_absolute()
                && link.is_file()
                && fs_err::canonicalize(&link)? != python
            {
                fs_err::copy(entry.path(), destination)?;
                continue;
            }
            #[cfg(unix)]
            fs_err::os::unix::fs::symlink(link, destination)?;
            #[cfg(windows)]
            {
                if kind.is_symlink_dir() {
                    fs_err::os::windows::fs::symlink_dir(link, destination)?;
                } else {
                    fs_err::os::windows::fs::symlink_file(link, destination)?;
                }
            }
        } else if kind.is_dir() {
            copy_environment(&entry.path(), &destination, python)?;
        } else if kind.is_file() {
            fs_err::copy(entry.path(), destination)?;
        } else {
            return Err(io::Error::other(format!(
                "Cannot copy special file `{}` in tool environment",
                entry.path().user_display()
            )));
        }
    }
    fs_err::set_permissions(target, fs_err::metadata(source)?.permissions())
}
