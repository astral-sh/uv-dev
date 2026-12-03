//! Resolve and install a standalone distribution for the running executable.
use std::fmt::Write;
use std::str::FromStr;

use anyhow::{Context, Result};
use axoupdater::{AxoUpdater, AxoupdateError, UpdateRequest};
use owo_colors::OwoColorize;
use tracing::{debug, warn};
use uv_bin_install::{Binary, find_matching_version_for_target};
use uv_cli::version::target_triple;
use uv_client::BaseClientBuilder;
use uv_command_support::{ExitStatus, Printer};
use uv_pep440::{Version as Pep440Version, VersionSpecifier, VersionSpecifiers};
use uv_redacted::SafeUrl;
use uv_static::EnvVars;

use super::receipt::Managed;

/// Attempt to update the uv binary.
pub(crate) async fn self_update(
    version: Option<String>,
    token: Option<String>,
    dry_run: bool,
    printer: Printer,
    client_builder: BaseClientBuilder<'_>,
) -> Result<ExitStatus> {
    if client_builder.is_offline() {
        writeln!(
            printer.stderr_important(),
            "{}",
            format_args!(
                "{}{} Self-update is not possible because network connectivity is disabled (i.e., with `--offline`)",
                "error".red().bold(),
                ":".bold()
            )
        )?;
        return Ok(ExitStatus::Failure);
    }

    let install = Managed::current()?;
    writeln!(
        printer.stderr(),
        "{}{} Checking for updates...",
        "info".cyan().bold(),
        ":".bold()
    )?;

    if install.repository() != ("astral-sh", "uv")
        || std::env::var_os(EnvVars::UV_INSTALLER_GITHUB_BASE_URL).is_some()
        || std::env::var_os(EnvVars::UV_INSTALLER_GHE_BASE_URL).is_some()
    {
        return custom_update(version, token, dry_run, printer, client_builder).await;
    }

    let retry_policy = client_builder.retry_policy();
    let client = client_builder.retries(0).build()?;
    let constraints = official_target_version_specifiers(version.as_deref())?;
    let resolved = find_matching_version_for_target(
        Binary::Uv,
        target_triple(),
        constraints.as_ref(),
        None,
        &client,
        &retry_policy,
    )
    .await
    .with_context(|| match version.as_deref() {
        Some(version) => format!("Failed to resolve uv version `{version}`"),
        None => "Failed to resolve the latest uv version".to_string(),
    })?;

    let current = env!("CARGO_PKG_VERSION");
    let current_version = Pep440Version::from_str(current)?;
    let tag = &resolved.tag;
    if !is_update_needed(&current_version, &resolved.version, version.is_some()) {
        let latest = if version.is_none() {
            " (the latest version)"
        } else {
            ""
        };
        writeln!(
            printer.stderr(),
            "{}{} You're already on version {} of uv{latest}.",
            "success".green().bold(),
            ":".bold(),
            format!("v{current}").bold().cyan()
        )?;
        return Ok(ExitStatus::Success);
    }
    if dry_run {
        writeln!(
            printer.stderr_important(),
            "Would update uv from {} to {}",
            format!("v{current}").bold().white(),
            format!("v{tag}").bold().white()
        )?;
        return Ok(ExitStatus::Success);
    }

    let origin = SafeUrl::parse("https://github.com")?;
    let archive = resolved.archive;
    let override_url = [EnvVars::UV_DOWNLOAD_URL, "INSTALLER_DOWNLOAD_URL"]
        .into_iter()
        .filter_map(|var| std::env::var(var).ok())
        .find(|value| !value.is_empty())
        .map(|base| {
            SafeUrl::parse(&format!(
                "{}/{}",
                base.trim_end_matches('/'),
                archive_name()
            ))
        })
        .transpose()?;
    let target_version = semver::Version::parse(tag)?;
    let staged = archive
        .extract_verified(
            install.directory(),
            &client,
            retry_policy,
            override_url.as_ref(),
            token.as_deref().map(|token| (&origin, token)),
        )
        .await?;
    let dir = if cfg!(windows) {
        staged.path().to_owned()
    } else {
        staged.path().join(format!("uv-{}", target_triple()))
    };
    install.replace(&dir, target_version).await?;
    let direction = if current_version > resolved.version {
        "Downgraded"
    } else {
        "Upgraded"
    };
    writeln!(
        printer.stderr(),
        "{}{} {direction} uv from {} to {}! {}",
        "success".green().bold(),
        ":".bold(),
        format!("v{current}").bold().cyan(),
        format!("v{tag}").bold().cyan(),
        format!("https://github.com/astral-sh/uv/releases/tag/{tag}").cyan()
    )?;
    Ok(ExitStatus::Success)
}

fn archive_name() -> String {
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    format!("uv-{}.{extension}", target_triple())
}

/// Parse an explicit `uv self update` target version for the official public case.
///
/// To preserve existing tag-based behavior, only exact `major.minor.patch` release versions are
/// accepted. Inputs that normalize to a different version string, such as `0.10` or `v0.10.0`,
/// are rejected instead of being silently rewritten.
fn official_target_version_specifiers(
    target_version: Option<&str>,
) -> Result<Option<VersionSpecifiers>> {
    let Some(target_version) = target_version else {
        return Ok(None);
    };

    let pep440_version = Pep440Version::from_str(target_version)
        .with_context(|| format!("Failed to parse version specifier `{target_version}`"))?;
    if pep440_version.to_string() != target_version || pep440_version.release().len() < 3 {
        warn!(
            "Rejecting explicit self-update version specifier `{target_version}` after parsing it as `{pep440_version}`"
        );
        anyhow::bail!(
            "Failed to parse version specifier `{target_version}`: explicit versions must include an exact major.minor.patch release"
        );
    }

    Ok(Some(VersionSpecifiers::from(
        VersionSpecifier::equals_version(pep440_version),
    )))
}

fn is_update_needed(
    current_version: &Pep440Version,
    target_version: &Pep440Version,
    has_target_version: bool,
) -> bool {
    if has_target_version {
        current_version != target_version
    } else {
        current_version < target_version
    }
}

async fn custom_update(
    version: Option<String>,
    token: Option<String>,
    dry_run: bool,
    printer: Printer,
    client_builder: BaseClientBuilder<'_>,
) -> Result<ExitStatus> {
    let mut updater = AxoUpdater::new_for("uv");
    let updater_client = client_builder.build()?;
    updater
        .set_client(updater_client.raw_client().clone())
        .disable_installer_output();

    if let Some(ref token) = token {
        updater.set_github_token(token);
    }

    let updater = updater.load_receipt()?;
    anyhow::ensure!(
        updater.check_receipt_is_for_this_executable()?,
        "Install receipt belongs to another installation"
    );
    updater.set_current_version(env!("CARGO_PKG_VERSION").parse()?)?;
    debug!("Using custom self-update path");

    let update_request = if let Some(version) = version {
        UpdateRequest::SpecificTag(version)
    } else {
        UpdateRequest::Latest
    };

    updater.configure_version_specifier(update_request.clone());

    if dry_run {
        // TODO(charlie): `updater.fetch_release` isn't public, so we can't say what the latest
        // version is.
        if updater.is_update_needed().await? {
            let version = match update_request {
                UpdateRequest::Latest | UpdateRequest::LatestMaybePrerelease => {
                    "the latest version".to_string()
                }
                UpdateRequest::SpecificTag(version) | UpdateRequest::SpecificVersion(version) => {
                    format!("v{version}")
                }
            };
            writeln!(
                printer.stderr_important(),
                "Would update uv from {} to {}",
                format!("v{}", env!("CARGO_PKG_VERSION")).bold().white(),
                version.bold().white(),
            )?;
        } else {
            writeln!(
                printer.stderr(),
                "{}",
                format_args!(
                    "You're on the latest version of uv ({})",
                    format!("v{}", env!("CARGO_PKG_VERSION")).bold().white()
                )
            )?;
        }
        return Ok(ExitStatus::Success);
    }

    run_custom_updater(updater, printer, token.is_some()).await
}

async fn run_custom_updater(
    updater: &mut AxoUpdater,
    printer: Printer,
    has_token: bool,
) -> Result<ExitStatus> {
    match updater.run().await {
        Ok(Some(result)) => {
            let direction = if result
                .old_version
                .as_ref()
                .is_some_and(|old_version| *old_version > result.new_version)
            {
                "Downgraded"
            } else {
                "Upgraded"
            };

            let version_information = if let Some(old_version) = result.old_version {
                format!(
                    "from {} to {}",
                    format!("v{old_version}").bold().cyan(),
                    format!("v{}", result.new_version).bold().cyan(),
                )
            } else {
                format!("to {}", format!("v{}", result.new_version).bold().cyan())
            };

            writeln!(
                printer.stderr_important(),
                "{}",
                format_args!(
                    "{}{} {direction} uv {}! {}",
                    "success".green().bold(),
                    ":".bold(),
                    version_information,
                    format!(
                        "https://github.com/astral-sh/uv/releases/tag/{}",
                        result.new_version_tag
                    )
                    .cyan()
                )
            )?;
        }
        Ok(None) => {
            writeln!(
                printer.stderr(),
                "{}",
                format_args!(
                    "{}{} You're on the latest version of uv ({})",
                    "success".green().bold(),
                    ":".bold(),
                    format!("v{}", env!("CARGO_PKG_VERSION")).bold().cyan()
                )
            )?;
        }
        Err(err) => {
            return if let AxoupdateError::Reqwest(err) = err {
                if err.status() == Some(http::StatusCode::FORBIDDEN) && !has_token {
                    writeln!(
                        printer.stderr_important(),
                        "{}",
                        format_args!(
                            "{}{} GitHub API rate limit exceeded. Please provide a GitHub token via the {} option.",
                            "error".red().bold(),
                            ":".bold(),
                            "`--token`".green().bold()
                        )
                    )?;
                    Ok(ExitStatus::Error)
                } else {
                    Err(err.into())
                }
            } else {
                Err(err.into())
            };
        }
    }

    Ok(ExitStatus::Success)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_official_target_version_specifiers() {
        assert_eq!(official_target_version_specifiers(None).unwrap(), None);
        assert_eq!(
            official_target_version_specifiers(Some("1.2.3")).unwrap(),
            Some(VersionSpecifiers::from(VersionSpecifier::equals_version(
                Pep440Version::new([1, 2, 3]),
            )))
        );
        assert!(official_target_version_specifiers(Some("0.10")).is_err());
        assert!(official_target_version_specifiers(Some("v1.2.3")).is_err());
    }

    #[test]
    fn test_official_update_needed() {
        assert!(!is_update_needed(
            &Pep440Version::new([1, 2, 3]),
            &Pep440Version::new([1, 2, 3]),
            false,
        ));
        assert!(is_update_needed(
            &Pep440Version::new([1, 2, 3]),
            &Pep440Version::new([1, 2, 4]),
            false,
        ));
        assert!(!is_update_needed(
            &Pep440Version::new([1, 2, 4]),
            &Pep440Version::new([1, 2, 3]),
            false,
        ));
        assert!(!is_update_needed(
            &Pep440Version::new([1, 2, 3]),
            &Pep440Version::new([1, 2, 3]),
            true,
        ));
        assert!(is_update_needed(
            &Pep440Version::new([1, 2, 4]),
            &Pep440Version::new([1, 2, 3]),
            true,
        ));
    }
}
