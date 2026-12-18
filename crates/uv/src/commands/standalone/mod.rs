//! Manage the executables in a standalone uv distribution.

use std::fmt::Write;

use anyhow::Result;

use uv_cli::SelfInstallArgs;
use uv_command_support::{ExitStatus, Printer};
use uv_fs::Simplified;

use self::files::{Installation, Running};
use self::receipt::{Receipt, SharedReceipt};

pub(super) use self::receipt::shared_path;

mod files;
mod receipt;

pub(crate) async fn install(args: SelfInstallArgs, printer: Printer) -> Result<ExitStatus> {
    let directory = std::path::absolute(args.install_dir)?;
    let running = Running::current()?;
    fs_err::create_dir_all(&directory)?;
    let staged = running.stage(&directory).await?;
    let installation = Installation::lock(&directory).await?;
    running.verify()?;
    let receipt = Receipt::new(installation.directory().simplified(), false)?;
    let shared = SharedReceipt::lock(shared_path()?).await?;
    installation.commit(staged.path(), || receipt.write(shared.path()))?;
    writeln!(
        printer.stderr(),
        "Installed uv {} to {}",
        env!("CARGO_PKG_VERSION"),
        directory.simplified_display(),
    )?;
    Ok(ExitStatus::Success)
}
