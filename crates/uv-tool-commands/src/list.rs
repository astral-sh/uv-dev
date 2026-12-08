use std::fmt::{self, Write};

use anyhow::Result;
use futures::StreamExt;
use itertools::Itertools;
use owo_colors::OwoColorize;
use rustc_hash::FxHashMap;

use uv_cache::{Cache, Refresh};
use uv_cache_info::Timestamp;
use uv_client::{BaseClientBuilder, RegistryClientBuilder};
use uv_configuration::Concurrency;
use uv_distribution_filename::DistFilename;
use uv_distribution_types::{IndexCapabilities, LocalSourceLocation, Requirement, RequiresPython};
use uv_fs::Simplified;
use uv_normalize::PackageName;
use uv_settings::{Combine, ResolverInstallerOptions, ResolverInstallerSettings};
use uv_tool::InstalledTools;
use uv_warnings::warn_user;

use uv_command_support::ExitStatus;
use uv_command_support::{Printer, ReportWriter};
use uv_resolve_operations::latest::LatestClient;
use uv_resolve_operations::reporters::LatestVersionReporter;

use serde::Serialize;
use uv_configuration::{ReportOutputFormat, ToolListOutput};
use uv_fs::PortablePathBuf;
use uv_install_operations::report::SchemaReport;
use uv_lock::EnvironmentReport;
use uv_pep440::Version;
use uv_preview::{Preview, PreviewFeature};

mod requirement;

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct CommandReport {
    /// The installed command name.
    name: String,
    /// Absolute path to the installed command.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
}

impl fmt::Display for CommandReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        cfg_select! {
            windows => {
                write!(
                    formatter,
                    "{} ({})",
                    self.name,
                    self.path.as_ref().simplified_display().to_string().replace('/', "\\")
                )
            },
            unix => {
                write!(formatter, "{} ({})", self.name, self.path.as_ref().simplified_display())
            },
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct ToolReport {
    /// Normalized name of the installed tool.
    name: PackageName,
    /// Installed version of the tool.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    version: Version,
    /// Source of the installed editable project, when available.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    editable_project_location: Option<LocalSourceLocation>,
    /// Latest available version when `--outdated` is requested, or null otherwise.
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    latest_version: Option<Version>,
    /// The tool environment and its Python interpreter.
    environment: EnvironmentReport,
    /// Commands installed from the tool environment.
    commands: Vec<CommandReport>,
    /// The tool target followed by its additional installation requirements.
    #[cfg_attr(
        feature = "schemars",
        schemars(with = "requirement::RequirementsReport")
    )]
    #[serde(flatten, serialize_with = "requirement::serialize")]
    requirements: Vec<Requirement>,
}

/// A tool directory that uv found but could not include in the results.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
struct SkippedTool {
    /// Normalized package name from the tool directory.
    name: PackageName,
    reason: SkipReason,
}

/// The part of the tool inventory or version check that could not be determined.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
enum SkipReason {
    /// The tool directory has no receipt.
    MissingReceipt,
    /// The receipt could not be parsed.
    InvalidReceipt,
    /// The tool environment or its interpreter could not be found.
    MissingEnvironment,
    /// The tool environment could not be opened.
    InvalidEnvironment,
    /// The expected distribution was absent from the tool environment.
    MissingDistribution,
    /// Reading installed distribution metadata failed.
    UnreadableMetadata,
    /// The configured sources offered no candidate for the outdated check.
    NoCandidate,
}

/// The preview `uv tool list` JSON report.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Default, Serialize)]
struct ToolListReport {
    /// Format information.
    schema: SchemaReport,
    /// Whether the list is filtered to tools with a newer version available.
    outdated_only: bool,
    /// Installed tools matching the filter, sorted by normalized name.
    tools: Vec<ToolReport>,
    /// Tools whose installation or update status could not be determined, sorted by name.
    skipped: Vec<SkippedTool>,
}

impl ToolListReport {
    fn render(
        &self,
        format: ReportOutputFormat,
        output: ToolListOutput,
        writer: ReportWriter<'_>,
    ) -> Result<()> {
        let printer = writer.printer();
        match format {
            ReportOutputFormat::Text => self.render_text(output, printer),
            ReportOutputFormat::Json | ReportOutputFormat::Jsonl => writer.write(self),
        }
    }

    fn render_text(&self, output: ToolListOutput, printer: Printer) -> Result<()> {
        for tool in &self.tools {
            let name = &tool.name;
            let version = &tool.version;

            let editable = tool
                .editable_project_location
                .as_ref()
                .map(|location| {
                    // Keep metadata-controlled paths on one line without terminal escape sequences.
                    let path = match location {
                        LocalSourceLocation::Path(path) => {
                            path.as_ref().simplified_display().to_string()
                        }
                        LocalSourceLocation::Url(url) => url.to_string(),
                    };
                    let path = anstream::adapter::strip_str(&path).to_string();
                    let mut escaped = String::with_capacity(path.len());
                    for character in path.chars() {
                        if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                            escaped.extend(character.escape_default());
                        } else {
                            escaped.push(character);
                        }
                    }
                    format!(" (editable from {escaped})")
                })
                .unwrap_or_default();

            let primary = || tool.requirements.iter().filter(|req| &req.name == name);
            let version_specifier = if output.contains(ToolListOutput::VERSION_SPECIFIERS) {
                requirement_label(
                    "required",
                    primary()
                        .map(|req| req.source.to_string())
                        .filter(|value| !value.is_empty()),
                )
            } else {
                String::new()
            };
            let extra_requirements = if output.contains(ToolListOutput::EXTRAS) {
                requirement_label("extras", primary().flat_map(|req| req.extras.iter()))
            } else {
                String::new()
            };
            let with_requirements = if output.contains(ToolListOutput::WITH) {
                requirement_label(
                    "with",
                    tool.requirements.iter().filter(|req| &req.name != name),
                )
            } else {
                String::new()
            };

            let python_version = if output.contains(ToolListOutput::PYTHON) {
                let python = tool.environment.python();
                format!(
                    " [{} {}]",
                    python.implementation().pretty(),
                    python.version()
                )
            } else {
                String::new()
            };

            let latest_version = tool
                .latest_version
                .as_ref()
                .map(|version| format!(" [latest: {version}]"))
                .unwrap_or_default();

            let heading = format!(
                "{name} v{version}{editable}{version_specifier}{extra_requirements}{with_requirements}{python_version}{latest_version}"
            );
            if output.contains(ToolListOutput::PATHS) {
                writeln!(
                    printer.stdout(),
                    "{} ({})",
                    heading.bold(),
                    tool.environment.path().simplified_display().cyan(),
                )?;
            } else {
                writeln!(printer.stdout(), "{}", heading.bold())?;
            }

            for command in &tool.commands {
                if output.contains(ToolListOutput::PATHS) {
                    writeln!(printer.stdout(), "- {}", command.to_string().cyan())?;
                } else {
                    writeln!(printer.stdout(), "- {}", command.name)?;
                }
            }
        }
        Ok(())
    }
}

fn requirement_label(label: &str, mut values: impl Iterator<Item = impl fmt::Display>) -> String {
    let values = values.join(", ");
    if values.is_empty() {
        String::new()
    } else {
        format!(" [{label}: {values}]")
    }
}

/// List installed tools.
pub async fn list(
    output: ToolListOutput,
    outdated: bool,
    output_format: ReportOutputFormat,
    args: ResolverInstallerOptions,
    filesystem: ResolverInstallerOptions,
    client_builder: BaseClientBuilder<'_>,
    concurrency: Concurrency,
    cache: &Cache,
    writer: ReportWriter<'_>,
    preview: Preview,
) -> Result<ExitStatus> {
    let printer = writer.printer();
    if matches!(output_format, ReportOutputFormat::Json)
        && !preview.is_enabled(PreviewFeature::JsonOutput)
    {
        warn_user!(
            "The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features {}` to disable this warning.",
            PreviewFeature::JsonOutput
        );
    }

    let installed_tools = InstalledTools::from_settings()?;
    let _lock = match installed_tools.lock().await {
        Ok(lock) => lock,
        Err(err)
            if err
                .as_io_error()
                .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
        {
            return render_no_tools(outdated, output_format, writer);
        }
        Err(err) => return Err(err.into()),
    };

    let mut tools = installed_tools.tools()?.into_iter().collect::<Vec<_>>();
    tools.sort_by_key(|(name, _)| name.clone());

    if tools.is_empty() {
        return render_no_tools(outdated, output_format, writer);
    }

    // Collect valid tools before checking for outdated versions.
    let mut valid_tools = Vec::new();
    let mut skipped = Vec::new();
    for (name, tool) in tools {
        let tool = match tool {
            Ok(tool) => tool,
            Err(error) => {
                warn_user!(
                    "Ignoring malformed tool `{name}` (run `{}` to remove)",
                    format!("uv tool uninstall {name}").green()
                );
                let reason = if matches!(error, uv_tool::Error::MissingToolReceipt(..)) {
                    SkipReason::MissingReceipt
                } else {
                    SkipReason::InvalidReceipt
                };
                skipped.push(SkippedTool { name, reason });
                continue;
            }
        };

        let tool_env = match installed_tools.get_environment(&name, cache) {
            Ok(Some(env)) => env,
            Ok(None) => {
                warn_user!(
                    "Tool `{name}` environment not found (run `{}` to reinstall)",
                    format!("uv tool install {name} --reinstall").green()
                );
                skipped.push(SkippedTool {
                    name,
                    reason: SkipReason::MissingEnvironment,
                });
                continue;
            }
            Err(error) => {
                warn_user!(
                    "{error} (run `{}` to reinstall)",
                    format!("uv tool install {name} --reinstall").green()
                );
                skipped.push(SkippedTool {
                    name,
                    reason: SkipReason::InvalidEnvironment,
                });
                continue;
            }
        };

        // Get the installed tool distribution.
        let distribution = match tool_env.installed_dist() {
            Ok(distribution) => distribution,
            Err(error) => {
                if let uv_tool::Error::EnvironmentError(error) = &error {
                    warn_user!(
                        "{error} (run `{}` to reinstall)",
                        format!("uv tool install {name} --reinstall").green()
                    );
                } else {
                    writeln!(printer.stderr(), "{error}")?;
                }
                let reason = if matches!(error, uv_tool::Error::MissingToolPackage(_)) {
                    SkipReason::MissingDistribution
                } else {
                    SkipReason::UnreadableMetadata
                };
                skipped.push(SkippedTool { name, reason });
                continue;
            }
        };

        valid_tools.push((name, tool, tool_env, distribution));
    }

    // Determine the latest version for each tool when `--outdated` is requested.
    let latest = if outdated && !valid_tools.is_empty() {
        let download_concurrency = concurrency.downloads_semaphore.clone();

        let reporter = LatestVersionReporter::new(printer, valid_tools.len() as u64);

        // Fetch the latest version for each tool.
        let mut fetches = futures::stream::iter(&valid_tools)
            .map(|(name, tool, tool_env, _version)| {
                let client_builder = client_builder.clone();
                let download_concurrency = download_concurrency.clone();
                let args = args.clone();
                let filesystem = filesystem.clone();
                async move {
                    let capabilities = IndexCapabilities::default();
                    let receipt = ResolverInstallerOptions::from(tool.options().clone());
                    let settings = ResolverInstallerSettings::try_from(
                        args.combine(receipt.combine(filesystem)),
                    )?;
                    let interpreter = tool_env.environment().interpreter();

                    let client = RegistryClientBuilder::new(
                        client_builder
                            .clone()
                            .keyring(settings.resolver.keyring_provider),
                        cache.clone().with_refresh(Refresh::All(Timestamp::now())),
                    )
                    .index_locations(settings.resolver.index_locations.clone())
                    .index_strategy(settings.resolver.index_strategy)
                    .markers(interpreter.markers())
                    .platform(interpreter.platform())
                    .build()?;

                    let requires_python = RequiresPython::greater_than_equal_version(
                        interpreter.python_full_version(),
                    );
                    let latest_client = LatestClient {
                        client: &client,
                        capabilities: &capabilities,
                        prerelease: &settings.resolver.prerelease,
                        exclude_newer: &settings.resolver.exclude_newer,
                        index_locations: &settings.resolver.index_locations,
                        tags: None,
                        requires_python: Some(&requires_python),
                    };

                    let latest = latest_client
                        .find_latest(name, None, &download_concurrency)
                        .await?;
                    Ok::<(&PackageName, Option<DistFilename>), anyhow::Error>((name, latest))
                }
            })
            .buffer_unordered(concurrency.downloads);

        let mut map = FxHashMap::default();
        while let Some((name, version)) = fetches.next().await.transpose()? {
            reporter.on_fetch_progress(name, version.as_ref().map(DistFilename::version));
            map.insert(name.clone(), version);
        }
        reporter.on_fetch_complete();
        map
    } else {
        FxHashMap::default()
    };

    let tools = valid_tools
        .into_iter()
        .filter_map(|(name, tool, tool_env, distribution)| {
            let version = distribution.version().clone();
            let latest_version = latest
                .get(&name)
                .and_then(Option::as_ref)
                .map(|filename| filename.version().clone());
            if outdated {
                let Some(latest_version) = &latest_version else {
                    skipped.push(SkippedTool {
                        name,
                        reason: SkipReason::NoCandidate,
                    });
                    return None;
                };
                if latest_version <= &version {
                    return None;
                }
            }

            let editable_project_location =
                LocalSourceLocation::editable_project(&distribution, tool.requirements());
            let commands = tool
                .entrypoints()
                .iter()
                .map(|entrypoint| CommandReport {
                    name: entrypoint.name.clone(),
                    path: entrypoint.install_path.as_path().into(),
                })
                .collect();
            let environment = EnvironmentReport::from(tool_env.environment())
                .with_path(installed_tools.tool_dir(&name).as_path().into());

            Some(ToolReport {
                name,
                version,
                editable_project_location,
                latest_version,
                environment,
                commands,
                requirements: tool.into_requirements(),
            })
        })
        .collect();

    skipped.sort_by(|a, b| a.name.cmp(&b.name));
    let report = ToolListReport {
        schema: SchemaReport::default(),
        outdated_only: outdated,
        tools,
        skipped,
    };
    report.render(output_format, output, writer)?;
    Ok(ExitStatus::Success)
}

fn render_no_tools(
    outdated_only: bool,
    format: ReportOutputFormat,
    writer: ReportWriter<'_>,
) -> Result<ExitStatus> {
    let printer = writer.printer();
    match format {
        ReportOutputFormat::Text => writeln!(printer.stderr(), "No tools installed")?,
        ReportOutputFormat::Json | ReportOutputFormat::Jsonl => {
            ToolListReport {
                outdated_only,
                ..ToolListReport::default()
            }
            .render(format, ToolListOutput::empty(), writer)?;
        }
    }
    Ok(ExitStatus::Success)
}

/// JSON report and JSONL record schemas for tool-list.
#[cfg(feature = "schemars")]
pub fn tool_list_schemas() -> (schemars::Schema, schemars::Schema) {
    uv_command_support::report::report_schemas::<ToolListReport>()
}
