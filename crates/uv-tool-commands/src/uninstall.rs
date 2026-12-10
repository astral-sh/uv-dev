use std::fmt::Write;

use anyhow::{Result, bail};
use itertools::Itertools;
use owo_colors::OwoColorize;
use tracing::debug;

use uv_fs::Simplified;
use uv_normalize::PackageName;
use uv_tool::{InstalledTools, Tool, ToolEntrypoint};

use uv_command_support::ExitStatus;
use uv_command_support::Printer;

use crate::ownership::{Receipts, owned_launchers};

/// Uninstall a tool.
pub async fn uninstall(name: Vec<PackageName>, printer: Printer) -> Result<ExitStatus> {
    let installed_tools = InstalledTools::from_settings()?.init()?;
    let _lock = match installed_tools.lock().await {
        Ok(lock) => lock,
        Err(err)
            if err
                .as_io_error()
                .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
        {
            if !name.is_empty() {
                for name in name {
                    writeln!(printer.stderr(), "`{name}` is not installed")?;
                }
                return Ok(ExitStatus::Success);
            }
            writeln!(printer.stderr(), "Nothing to uninstall")?;
            return Ok(ExitStatus::Success);
        }
        Err(err) => return Err(err.into()),
    };

    // Keep the root and its lock file in place. Processes already waiting on the lock must not
    // acquire a different lock from processes that start after this uninstallation.
    do_uninstall(&installed_tools, name, printer).await?;

    Ok(ExitStatus::Success)
}

/// Perform the uninstallation.
async fn do_uninstall(
    installed_tools: &InstalledTools,
    names: Vec<PackageName>,
    printer: Printer,
) -> Result<()> {
    let mut entrypoints = Vec::new();
    if names.is_empty() {
        let tools = installed_tools.tools()?;
        if tools.is_empty() {
            writeln!(printer.stderr(), "Nothing to uninstall")?;
            return Ok(());
        }
        let mut remaining = tools.into_iter();
        while let Some((name, receipt)) = remaining.next() {
            entrypoints.extend(
                uninstall_tool(
                    &name,
                    receipt.ok(),
                    installed_tools,
                    Some(remaining.as_slice()),
                    printer,
                )
                .await?,
            );
        }
    } else {
        for name in names {
            let receipt = installed_tools.get_tool_receipt(&name)?;
            entrypoints
                .extend(uninstall_tool(&name, receipt, installed_tools, None, printer).await?);
        }
    }
    entrypoints.sort_unstable_by(|a, b| a.name.cmp(&b.name));

    if entrypoints.is_empty() {
        return Ok(());
    }

    let s = if entrypoints.len() == 1 { "" } else { "s" };
    writeln!(
        printer.stderr(),
        "Uninstalled {} executable{s}: {}",
        entrypoints.len(),
        entrypoints
            .iter()
            .map(|entrypoint| entrypoint.name.bold())
            .join(", ")
    )?;

    Ok(())
}

/// Uninstall a tool.
async fn uninstall_tool(
    name: &PackageName,
    receipt: Option<Tool>,
    tools: &InstalledTools,
    remaining: Option<&Receipts>,
    printer: Printer,
) -> Result<Vec<ToolEntrypoint>> {
    let Some(receipt) = receipt else {
        // Without a receipt we can remove the environment but cannot identify its exports.
        match tools.remove_environment(name) {
            Ok(()) => writeln!(
                printer.stderr(),
                "Removed dangling environment for `{name}`"
            )?,
            Err(err)
                if err
                    .as_io_error()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
            {
                bail!("`{name}` is not installed");
            }
            Err(err) => return Err(err.into()),
        }
        return Ok(Vec::new());
    };

    let mut owned = owned_launchers(
        tools,
        name,
        None,
        receipt
            .entrypoints()
            .iter()
            .map(|entry| entry.install_path.clone()),
        remaining,
    )?;
    let entrypoints = receipt
        .entrypoints()
        .iter()
        .filter(|entry| owned.remove(&entry.install_path))
        .cloned()
        .collect::<Vec<_>>();

    #[cfg(windows)]
    let itself = std::env::current_exe().ok();

    // On Windows, a retry needs the original scripts to identify any remaining
    // launchers. Keep the environment intact until they have all been removed.
    for entrypoint in &entrypoints {
        debug!(
            "Removing executable: {}",
            entrypoint.install_path.user_display()
        );

        #[cfg(windows)]
        if itself.as_ref().is_some_and(|itself| {
            std::path::absolute(&entrypoint.install_path).is_ok_and(|target| *itself == target)
        }) {
            self_replace::self_delete()?;
            continue;
        }

        match fs_err::tokio::remove_file(&entrypoint.install_path).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                debug!(
                    "Executable not found: {}",
                    entrypoint.install_path.user_display()
                );
            }
            Err(err) => {
                return Err(err.into());
            }
        }
    }

    tools.remove_environment(name)?;
    if entrypoints.is_empty() {
        writeln!(printer.stderr(), "Removed environment for `{name}`")?;
    }
    Ok(entrypoints)
}
