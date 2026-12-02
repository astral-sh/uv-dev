use std::fmt::Write;
use std::path::Path;

use anyhow::{Context, Result};
use futures::{StreamExt, stream};
use serde::Serialize;
use uv_cache::Cache;
use uv_cli::DownloadFormat;
use uv_client::{BaseClientBuilder, PackedArchive, RegistryClientBuilder};
use uv_configuration::Concurrency;
use uv_normalize::PackageName;
use uv_preview::{Preview, PreviewFeature};
use uv_resolver::LockedArtifact;
use uv_warnings::warn_user;
use uv_workspace::{DiscoveryOptions, MemberDiscovery, VirtualProject, WorkspaceCache};

use crate::commands::ExitStatus;
use crate::commands::project::lock_target::LockTarget;
use crate::printer::Printer;
use crate::settings::ResolverSettings;

/// Populate the packed cache from the existing universal lockfile.
pub(crate) async fn download(
    project_dir: &Path,
    dry_run: bool,
    output_format: DownloadFormat,
    settings: ResolverSettings,
    client_builder: BaseClientBuilder<'_>,
    concurrency: Concurrency,
    cache: &Cache,
    workspace_cache: &WorkspaceCache,
    printer: Printer,
    preview: Preview,
) -> Result<ExitStatus> {
    if !preview.is_enabled(PreviewFeature::DownloadCommand) {
        warn_user!(
            "`uv download` is experimental and may change without warning. Pass `--preview-features {}` to disable this warning.",
            PreviewFeature::DownloadCommand
        );
    }

    let project = VirtualProject::discover(
        project_dir,
        &DiscoveryOptions {
            members: MemberDiscovery::None,
            ..DiscoveryOptions::default()
        },
        cache,
        workspace_cache,
    )
    .await?;
    let target = LockTarget::Workspace(project.workspace());
    let lock = target
        .read()
        .await?
        .context("No uv.lock found; run `uv lock` first")?;
    let mut artifacts = Vec::new();
    for package in lock.packages() {
        if package.git_sha().is_some() {
            warn_user!(
                "Git source `{}` is not included in the packed archive cache",
                package.name()
            );
        }
        for artifact in package.artifacts(target.install_path())? {
            artifacts.push((package.name().clone(), artifact));
        }
    }
    let client = if dry_run {
        None
    } else {
        Some(
            RegistryClientBuilder::new(client_builder, cache.clone())
                .index_locations(settings.index_locations)
                .index_strategy(settings.index_strategy)
                .keyring(settings.keyring_provider)
                .build()?,
        )
    };
    let results = stream::iter(artifacts)
        .map(|(name, artifact)| {
            let client = client.as_ref();
            async move {
                let status = if let Some(client) = client {
                    PackedArchive::download(
                        cache,
                        client,
                        &name,
                        &artifact.url,
                        artifact.hash.as_ref(),
                        artifact.size,
                    )
                    .await
                    .map(|downloaded| {
                        if downloaded {
                            DistributionStatus::Downloaded
                        } else {
                            DistributionStatus::Cached
                        }
                    })
                    .with_context(|| format!("Failed to download `{name}` from {}", artifact.url))
                } else {
                    PackedArchive::is_cached(
                        cache,
                        &name,
                        &artifact.url,
                        artifact.hash.as_ref(),
                        artifact.size,
                    )
                    .await
                    .map(|cached| {
                        if cached {
                            DistributionStatus::Cached
                        } else {
                            DistributionStatus::WouldDownload
                        }
                    })
                    .with_context(|| format!("Failed to inspect `{name}` at {}", artifact.url))
                };
                (name, artifact, status)
            }
        })
        .buffered(concurrency.downloads);
    futures::pin_mut!(results);
    let mut distributions = Vec::new();
    let mut first_error = None;
    while let Some((name, artifact, status)) = results.next().await {
        let status = match status {
            Ok(status) => status,
            Err(err) => {
                if matches!(output_format, DownloadFormat::Text) {
                    return Err(err);
                }
                first_error.get_or_insert(err);
                DistributionStatus::Failed
            }
        };
        distributions.push(DistributionReport::new(&name, artifact, status));
    }
    DownloadReport::new(distributions, dry_run).write(output_format, printer)?;
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(ExitStatus::Success)
}

#[derive(Debug, Serialize)]
struct DownloadReport {
    schema: SchemaReport,
    dry_run: bool,
    distributions: Vec<DistributionReport>,
    summary: SummaryReport,
}

impl DownloadReport {
    fn new(distributions: Vec<DistributionReport>, dry_run: bool) -> Self {
        let summary = SummaryReport::from_distributions(&distributions);
        Self {
            schema: SchemaReport::default(),
            dry_run,
            distributions,
            summary,
        }
    }

    fn write(&self, output_format: DownloadFormat, printer: Printer) -> Result<()> {
        match output_format {
            DownloadFormat::Text if self.dry_run => writeln!(
                printer.stderr(),
                "Would download {} distributions ({} total)",
                self.summary.would_download,
                self.summary.total
            )?,
            DownloadFormat::Text => writeln!(
                printer.stderr(),
                "Downloaded {} distributions ({} total)",
                self.summary.downloaded,
                self.summary.total
            )?,
            DownloadFormat::Json => writeln!(
                printer.stdout_important(),
                "{}",
                serde_json::to_string_pretty(self)?
            )?,
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize)]
struct SchemaReport {
    version: SchemaVersion,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "snake_case")]
enum SchemaVersion {
    #[default]
    Preview,
}

#[derive(Debug, Serialize)]
struct DistributionReport {
    name: String,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    status: DistributionStatus,
}

impl DistributionReport {
    fn new(name: &PackageName, artifact: LockedArtifact, status: DistributionStatus) -> Self {
        Self {
            name: name.to_string(),
            url: artifact.url.to_string(),
            hash: artifact.hash.map(|hash| hash.to_string()),
            size: artifact.size,
            status,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DistributionStatus {
    Cached,
    Downloaded,
    WouldDownload,
    Failed,
}

#[derive(Debug, Default, Serialize)]
struct SummaryReport {
    downloaded: usize,
    cached: usize,
    would_download: usize,
    failed: usize,
    total: usize,
}

impl SummaryReport {
    fn from_distributions(distributions: &[DistributionReport]) -> Self {
        let mut summary = Self {
            total: distributions.len(),
            ..Self::default()
        };
        for distribution in distributions {
            match distribution.status {
                DistributionStatus::Downloaded => summary.downloaded += 1,
                DistributionStatus::Cached => summary.cached += 1,
                DistributionStatus::WouldDownload => summary.would_download += 1,
                DistributionStatus::Failed => summary.failed += 1,
            }
        }
        summary
    }
}
