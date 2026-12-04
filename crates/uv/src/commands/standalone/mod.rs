//! Manage the executables in a standalone uv distribution.

use std::fmt::Write;
use std::path::PathBuf;

use anyhow::{Context, Result};

use uv_cli::SelfInstallArgs;
use uv_command_support::{ExitStatus, Printer};
use uv_fs::Simplified;
use uv_static::{EnvVars, parse_boolish_environment_variable};

use self::files::Running;
use self::receipt::{Executable, RECEIPT_NAME, Receipt, Receipts};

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
        let directory = if let Some(directory) = args.install_dir.or(args.unmanaged) {
            std::path::absolute(directory)?
        } else if let Some(directory) = env_path(EnvVars::UV_INSTALL_DIR)
            .or_else(|| env_path("CARGO_DIST_FORCE_INSTALL_DIR"))
            .or(unmanaged_dir)
        {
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

pub(crate) async fn install(args: SelfInstallArgs, printer: Printer) -> Result<ExitStatus> {
    #[cfg(windows)]
    if args.clean_backup {
        files::clean_backup().await?;
        return Ok(ExitStatus::Success);
    }
    if args.print_receipt_name {
        writeln!(printer.stdout(), "{RECEIPT_NAME}")?;
        return Ok(ExitStatus::Success);
    }
    let Options {
        directory,
        managed,
        modify_path,
    } = Options::resolve(args)?;
    let running = Running::current()?;
    fs_err::create_dir_all(&directory)?;
    let staged = running.stage(&directory).await?;
    let receipts = Receipts::lock(&directory, false).await?;
    let installation = receipts.installation();
    let receipt = managed
        .then(|| {
            Receipt::new(
                installation.directory().simplified(),
                staged.path(),
                Executable::ALL,
                modify_path,
            )
        })
        .transpose()?;
    installation.commit(
        &running,
        Some((staged.path(), Executable::ALL)),
        Executable::ALL,
        || receipts.commit(receipt.as_ref()),
    )?;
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

pub(crate) async fn uninstall(dry_run: bool, printer: Printer) -> Result<ExitStatus> {
    let install = receipt::Managed::current()?;
    install.uninstall(dry_run).await?;
    let path = install.directory();
    let directory = path.simplified_display();
    if dry_run {
        writeln!(
            printer.stderr_important(),
            "Would uninstall uv from {directory}"
        )?;
    } else {
        writeln!(printer.stderr(), "Uninstalled uv from {directory}")?;
    }
    Ok(ExitStatus::Success)
}
