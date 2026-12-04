//! Stage a complete distribution before changing the installation directory.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use same_file::Handle;
use tempfile::TempDir;

use uv_fs::{LockedFile, LockedFileMode, Simplified};

use super::receipt::Executable;

const LOCK: &str = ".uv-install.lock";
const BACKUP_PREFIX: &str = ".uv-backup-";

pub(super) struct Running {
    pub(super) directory: PathBuf,
    identity: Handle,
}

impl Running {
    pub(super) fn current() -> Result<Self> {
        let path = fs_err::canonicalize(std::env::current_exe()?)?;
        let directory = path
            .parent()
            .context("Missing executable directory")?
            .to_owned();
        // Linux exposes the loaded image even after its filename has been replaced.
        #[cfg(target_os = "linux")]
        let identity = Handle::from_path("/proc/self/exe").or_else(|_| Handle::from_path(&path))?;
        #[cfg(not(target_os = "linux"))]
        let identity = Handle::from_path(&path)?;
        Ok(Self {
            directory,
            identity,
        })
    }

    pub(super) fn verify(&self) -> Result<()> {
        let path = self.directory.join(Executable::Uv.name());
        ensure!(
            Handle::from_path(&path)? == self.identity,
            "The executable at `{}` does not identify the running uv",
            path.simplified_display(),
        );
        Ok(())
    }

    pub(super) async fn stage(&self, destination: &Path) -> Result<TempDir> {
        // When copying from another managed installation, finish reading before acquiring
        // the destination lock. Two installations can be copied in opposite directions.
        let path = self.directory.join(LOCK);
        let _source =
            match LockedFile::acquire(&path, LockedFileMode::Shared, "uv installation").await {
                Ok(lock) => Some(lock),
                // A distribution may be unpacked on read-only media.
                Err(err)
                    if err.as_io_error().is_some_and(|e| {
                        matches!(
                            e.kind(),
                            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                        )
                    }) =>
                {
                    match fs_err::File::open(&path) {
                        Ok(file) => Some(
                            LockedFile::lock_file(file, LockedFileMode::Shared, "uv installation")
                                .await?,
                        ),
                        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                        Err(err) => return Err(err.into()),
                    }
                }
                Err(err) => return Err(err.into()),
            };
        self.verify()?;
        let staged = tempfile::tempdir_in(destination)?;
        for &binary in Executable::ALL {
            let path = self.directory.join(binary.name());
            ensure!(
                fs_err::metadata(&path)?.is_file(),
                "Expected a file at `{}`",
                path.simplified_display()
            );
            fs_err::copy(&path, staged.path().join(binary.name()))?;
        }
        self.verify()?;
        Ok(staged)
    }
}

pub(super) struct Installation {
    directory: PathBuf,
    _lock: LockedFile,
}

impl Installation {
    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(super) async fn lock(directory: &Path) -> Result<Self> {
        let directory = fs_err::canonicalize(directory)?;
        let lock = LockedFile::acquire(
            directory.join(LOCK),
            LockedFileMode::Exclusive,
            "uv installation",
        )
        .await?;
        #[cfg(windows)]
        discard_backups(&directory);
        Ok(Self {
            directory,
            _lock: lock,
        })
    }

    /// Replace the executables, committing the receipt last. All renames are synchronous
    /// so a cancelled task cannot release the lock with a filesystem mutation in flight.
    pub(super) fn commit(
        &self,
        running: &Running,
        incoming: Option<(&Path, &[Executable])>,
        owned: &[Executable],
        write_receipt: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        running.verify()?;
        let backup = tempfile::Builder::new()
            .prefix(BACKUP_PREFIX)
            .tempdir_in(&self.directory)?;
        let mut changes = Vec::new();
        let result = (|| {
            for &binary in Executable::ALL {
                let source = incoming.filter(|(_, files)| files.contains(&binary));
                if source.is_none() && !owned.contains(&binary) {
                    continue;
                }
                let path = self.directory.join(binary.name());
                let previous = backup.path().join(binary.name());
                let replaced = back_up(&path, &previous)?;
                if replaced {
                    changes.push((path.clone(), Some(previous)));
                }
                let Some((staged, _)) = source else {
                    #[cfg(unix)]
                    if replaced {
                        fs_err::remove_file(path)?;
                    }
                    continue;
                };
                ensure!(
                    !replaced || owned.contains(&binary),
                    "The install receipt does not own `{}`",
                    path.simplified_display()
                );
                fs_err::rename(staged.join(binary.name()), &path)?;
                if !replaced {
                    changes.push((path, None));
                }
            }
            write_receipt()
        })();
        if let Err(error) = result {
            let mut failures = Vec::new();
            for (path, previous) in changes.into_iter().rev() {
                let restored = if let Some(previous) = previous {
                    fs_err::rename(previous, path)
                } else {
                    fs_err::remove_file(path)
                };
                if let Err(err) = restored {
                    failures.push(err.to_string());
                }
            }
            if !failures.is_empty() {
                return Err(error).context(format!(
                    "Failed to restore the installation ({}). Recovery files are at `{}`",
                    failures.join(", "),
                    backup.keep().display()
                ));
            }
            return Err(error);
        }
        #[cfg(windows)]
        retire_backup(backup, running);
        Ok(())
    }
}

fn back_up(path: &Path, previous: &Path) -> Result<bool> {
    let metadata = match fs_err::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    ensure!(
        metadata.is_file() || metadata.is_symlink(),
        "Cannot replace `{}`: expected an executable file",
        path.simplified_display()
    );
    // A mapped image on Windows can be renamed, but cannot be overwritten.
    #[cfg(windows)]
    fs_err::rename(path, previous)?;
    // Keep the old file accessible by name up to the atomic rename on Unix.
    #[cfg(unix)]
    if metadata.is_symlink() {
        fs_err::os::unix::fs::symlink(fs_err::read_link(path)?, previous)?;
    } else if fs_err::hard_link(path, previous).is_err() {
        fs_err::copy(path, previous)?;
    }
    Ok(true)
}

pub(super) fn installer_command(directory: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(directory.join(Executable::Uv.name()));
    command.args(["--no-config", "--no-cache", "self", "install"]);
    for (name, _) in std::env::vars_os() {
        if name
            .as_encoded_bytes()
            .get(..3)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"UV_"))
        {
            command.env_remove(name);
        }
    }
    command
}

#[cfg(windows)]
const DISCARD: &[u8] = b"uv: committed installation\n";

#[cfg(windows)]
fn retire_backup(backup: TempDir, running: &Running) {
    let executable = backup.path().join(Executable::Uv.name());
    let path = backup.keep();
    if let Err(err) = fs_err::write(path.join("discard"), DISCARD) {
        tracing::debug!("Could not mark executable backup for cleanup: {err}");
        return;
    }
    // Only the running image is trusted to launch a cleanup process.
    if Handle::from_path(&executable).is_ok_and(|file| file == running.identity) {
        if !discard_companions(&path) {
            // A launcher may be waiting for this process to exit.
            use std::os::windows::process::CommandExt;
            use std::process::Stdio;
            match installer_command(&path)
                .arg("--clean-backup")
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(_) => return,
                Err(err) => tracing::debug!("Could not spawn executable cleanup: {err}"),
            }
        }
        if let Err(err) = self_replace::self_delete_at(&executable) {
            tracing::debug!("Could not schedule executable deletion: {err}");
        }
    }
    discard_backup(&path);
}

#[cfg(windows)]
fn discard_companions(path: &Path) -> bool {
    Executable::ALL
        .iter()
        .filter(|&&name| name != Executable::Uv)
        .all(|name| match fs_err::remove_file(path.join(name.name())) {
            Ok(()) => true,
            Err(err) => err.kind() == io::ErrorKind::NotFound,
        })
}

/// A launcher exits once the original uv process returns. For long-lived
/// processes the marker enables another installation to retry cleanup.
#[cfg(windows)]
pub(super) async fn clean_backup() -> Result<()> {
    use std::time::Duration;
    let running = Running::current()?;
    running.verify()?;
    let path = &running.directory;
    ensure!(
        is_discardable(path),
        "Expected a committed executable backup"
    );
    for _ in 0..100 {
        if discard_companions(path) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    self_replace::self_delete_outside_path(path)?;
    discard_backup(path);
    Ok(())
}

#[cfg(windows)]
fn discard_backup(path: &Path) {
    for &binary in Executable::ALL {
        if let Err(err) = fs_err::remove_file(path.join(binary.name()))
            && err.kind() != io::ErrorKind::NotFound
        {
            tracing::debug!("Retaining executable backup: {err}");
            return;
        }
    }
    let _ = fs_err::remove_file(path.join("discard"));
    let _ = fs_err::remove_dir(path);
}

#[cfg(windows)]
fn is_discardable(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Skip reparse points, including directory junctions.
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(BACKUP_PREFIX))
        && fs_err::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        && fs_err::read(path.join("discard")).ok().as_deref() == Some(DISCARD)
}

#[cfg(windows)]
fn discard_backups(directory: &Path) {
    let Ok(entries) = fs_err::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_discardable(&path) {
            discard_backup(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn restore_binaries_on_receipt_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let staged = tempfile::tempdir_in(dir.path())?;
        let uv = dir.path().join(Executable::Uv.name());
        fs_err::write(&uv, b"previous")?;
        for &name in Executable::ALL {
            fs_err::write(staged.path().join(name.name()), b"new")?;
        }
        let installation = Installation::lock(dir.path()).await?;
        let running = Running {
            directory: dir.path().to_owned(),
            identity: Handle::from_path(&uv)?,
        };
        let result = installation.commit(
            &running,
            Some((staged.path(), Executable::ALL)),
            &[Executable::Uv],
            || {
                assert_eq!(fs_err::read(&uv)?, b"new");
                anyhow::bail!("receipt unavailable");
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "receipt unavailable");
        assert_eq!(fs_err::read(&uv)?, b"previous");
        assert!(!dir.path().join(Executable::Uvx.name()).try_exists()?);
        Ok(())
    }
}
