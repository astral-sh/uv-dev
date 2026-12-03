//! Resolve and install a standalone distribution for the running executable.
use std::fmt::Write;
use std::str::FromStr;

use anyhow::{Context, Result};
use owo_colors::OwoColorize;
use semver::Version;
use tracing::warn;
use uv_bin_install::{Binary, ReleaseArchive, find_matching_version_for_target};
use uv_cli::version::target_triple;
use uv_client::BaseClientBuilder;
use uv_command_support::{ExitStatus, Printer};
use uv_pep440::{Version as Pep440Version, VersionSpecifier, VersionSpecifiers};
use uv_redacted::SafeUrl;
use uv_static::EnvVars;

use super::github::GitHub;
use super::receipt::Managed;

pub(super) struct Release {
    pub(super) version: Version,
    pub(super) page: SafeUrl,
    pub(super) origin: SafeUrl,
    pub(super) archive: ReleaseArchive,
}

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

    let retry_policy = client_builder.retry_policy();
    let client = client_builder.clone().retries(0).build()?;
    let github = GitHub::for_install(install.repository())?;
    let release = if let Some(github) = github {
        // Metadata requests use the client's retries. The archive uses a single
        // retry budget across all its download URLs.
        github
            .resolve(
                &client_builder.build()?,
                version.as_deref(),
                token.as_deref(),
            )
            .await?
    } else {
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

        Release {
            version: Version::parse(&resolved.tag)?,
            page: SafeUrl::parse(&format!(
                "https://github.com/astral-sh/uv/releases/tag/{}",
                resolved.tag
            ))?,
            origin: SafeUrl::parse("https://github.com")?,
            archive: resolved.archive,
        }
    };

    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let tag = &release.version;
    if !is_update_needed(&current, tag, version.is_some()) {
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

    let archive = release.archive;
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
    let staged = archive
        .extract_verified(
            install.directory(),
            &client,
            retry_policy,
            override_url.as_ref(),
            token.as_deref().map(|token| (&release.origin, token)),
        )
        .await?;
    let dir = if cfg!(windows) {
        staged.path().to_owned()
    } else {
        staged.path().join(format!("uv-{}", target_triple()))
    };
    install.replace(&dir, tag.clone()).await?;
    let direction = if current > *tag {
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
        release.page.cyan()
    )?;
    Ok(ExitStatus::Success)
}

pub(super) fn archive_name() -> String {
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
    current_version: &Version,
    target_version: &Version,
    has_target_version: bool,
) -> bool {
    if has_target_version {
        current_version != target_version
    } else {
        current_version < target_version
    }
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
    fn test_update_needed() {
        assert!(!is_update_needed(
            &Version::new(1, 2, 3),
            &Version::new(1, 2, 3),
            false,
        ));
        assert!(is_update_needed(
            &Version::new(1, 2, 3),
            &Version::new(1, 2, 4),
            false,
        ));
        assert!(!is_update_needed(
            &Version::new(1, 2, 4),
            &Version::new(1, 2, 3),
            false,
        ));
        assert!(!is_update_needed(
            &Version::new(1, 2, 3),
            &Version::new(1, 2, 3),
            true,
        ));
        assert!(is_update_needed(
            &Version::new(1, 2, 4),
            &Version::new(1, 2, 3),
            true,
        ));
    }
}
