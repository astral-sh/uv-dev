//! Manage the executables in a standalone uv distribution.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use uv_cli::SelfInstallArgs;
use uv_command_support::{ExitStatus, Printer};
use uv_fs::Simplified;
use uv_static::{EnvVars, parse_boolish_environment_variable};

use self::files::{Installation, Running};
use self::receipt::{Executable, Receipt, SharedReceipt};

pub(crate) use self::update::self_update;

mod files;
mod github;
mod receipt;
mod shell;
mod update;

/// Whether the running executable has a receipt that permits standalone updates.
pub(crate) fn is_managed() -> bool {
    receipt::Managed::current().is_ok()
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn env_flag(key: &'static str) -> Result<Option<bool>> {
    if std::env::var_os(key).is_none_or(|v| v.is_empty()) {
        return Ok(None);
    }
    Ok(parse_boolish_environment_variable(key)?)
}

fn cargo_home() -> Option<PathBuf> {
    env_path("CARGO_HOME").or_else(|| etcetera::home_dir().ok().map(|path| path.join(".cargo")))
}

#[derive(Debug)]
struct Options {
    directory: PathBuf,
    modify_path: bool,
    managed: bool,
}

impl Options {
    fn resolve(args: SelfInstallArgs) -> Result<Self> {
        let unmanaged_dir = env_path(EnvVars::UV_UNMANAGED_INSTALL);
        let unmanaged = args.unmanaged.is_some() || unmanaged_dir.is_some();
        let forced = args
            .install_dir
            .or(args.unmanaged)
            .or_else(|| env_path(EnvVars::UV_INSTALL_DIR))
            .or_else(|| env_path("CARGO_DIST_FORCE_INSTALL_DIR"))
            .or(unmanaged_dir);
        let directory = if let Some(directory) = forced {
            let mut directory = std::path::absolute(directory)?;
            // Released updaters can supply the Cargo prefix itself.
            if let Some(prefix) = cargo_home()
                && uv_fs::is_same_file_allow_missing(&directory, &std::path::absolute(prefix)?)
                    == Some(true)
            {
                directory.push("bin");
            }
            directory
        } else {
            uv_dirs::user_executable_directory(None)
                .context("Could not determine an installation directory. Set `UV_INSTALL_DIR`")?
        };
        let no_modify_path = match env_flag(EnvVars::UV_NO_MODIFY_PATH)? {
            Some(value) => value,
            None => env_flag("INSTALLER_NO_MODIFY_PATH")?.unwrap_or_default(),
        };
        Ok(Self {
            directory,
            modify_path: !unmanaged && !args.no_modify_path && !no_modify_path,
            managed: !unmanaged
                && !args.no_update
                && !env_flag(EnvVars::UV_DISABLE_UPDATE)?.unwrap_or_default(),
        })
    }
}

/// Unmanaged installations can run without a home or configuration directory.
/// Only acquire a shared receipt lock if another install has recorded this directory.
async fn existing_receipt(directory: &Path) -> Result<Option<SharedReceipt>> {
    let owned = |path: &Path| Receipt::read(path).is_ok_and(|r| r.belongs_to(directory));
    for path in receipt::shared_paths()? {
        if owned(&path) {
            let shared = SharedReceipt::lock(path).await?;
            if owned(shared.path()) {
                return Ok(Some(shared));
            }
        }
    }
    Ok(None)
}

pub(crate) async fn install(args: SelfInstallArgs, printer: Printer) -> Result<ExitStatus> {
    let Options {
        directory,
        managed,
        modify_path,
    } = Options::resolve(args)?;
    let running = Running::current()?;
    fs_err::create_dir_all(&directory)?;
    let staged = running.stage(&directory).await?;
    let installation = Installation::lock(&directory).await?;
    if managed {
        let receipt = Receipt::new(installation.directory().simplified(), modify_path)?;
        let shared = match existing_receipt(installation.directory()).await? {
            Some(shared) => shared,
            None => SharedReceipt::for_install().await?,
        };
        installation.commit(
            &running,
            staged.path(),
            Executable::ALL,
            Executable::ALL,
            || receipt.write(shared.path()),
        )?;
    } else {
        let shared = existing_receipt(installation.directory()).await?;
        installation.commit(
            &running,
            staged.path(),
            Executable::ALL,
            Executable::ALL,
            || {
                if let Some(shared) = &shared {
                    fs_err::remove_file(shared.path())?;
                }
                Ok(())
            },
        )?;
    }
    writeln!(
        printer.stderr(),
        "Installed uv {} to {}",
        env!("CARGO_PKG_VERSION"),
        directory.simplified_display(),
    )?;
    if modify_path {
        shell::configure(directory.simplified(), printer)
            .context("Installed uv, but failed to configure the shell")?;
    }
    Ok(ExitStatus::Success)
}
