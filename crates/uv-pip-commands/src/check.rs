use crate::check_report::Report;
use std::fmt::Write;
use std::time::Instant;
use uv_configuration::ReportOutputFormat;
use uv_preview::{Preview, PreviewFeature};
use uv_warnings::warn_user;

use anyhow::Result;
use owo_colors::OwoColorize;

use uv_cache::Cache;
use uv_configuration::TargetTriple;
use uv_distribution_types::DependencyMetadata;
use uv_installer::SitePackages;
use uv_python_discovery::find_environment;
use uv_python_types::{
    EnvironmentPreference, PythonArchitecture, PythonPreference, PythonRequest, PythonVersion,
};

use crate::reporters::report_target_environment;
use uv_command_support::ReportWriter;
use uv_command_support::{ExitStatus, elapsed};
use uv_resolve_operations::{resolution_markers, resolution_tags};

/// Check for incompatibilities in installed packages.
pub fn pip_check(
    output_format: ReportOutputFormat,
    preview: Preview,
    python_arch: Option<PythonArchitecture>,
    python: Option<&str>,
    system: bool,
    python_version: Option<&PythonVersion>,
    python_platform: Option<&TargetTriple>,
    dependency_metadata: &DependencyMetadata,
    cache: &Cache,
    writer: ReportWriter<'_>,
) -> Result<ExitStatus> {
    let printer = writer.printer();
    let start = Instant::now();

    if matches!(output_format, ReportOutputFormat::Json)
        && !preview.is_enabled(PreviewFeature::JsonOutput)
    {
        warn_user!(
            "The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features {}` to disable this warning.",
            PreviewFeature::JsonOutput
        );
    }

    // Detect the current Python interpreter.
    let environment = find_environment(
        &python.map(PythonRequest::parse).unwrap_or_default(),
        EnvironmentPreference::from_system_flag(system, false),
        PythonPreference::default().with_system_flag(system),
        python_arch,
        cache,
    )?;

    report_target_environment(&environment, cache, printer)?;

    // Build the installed index.
    let site_packages = SitePackages::from_environment(&environment)?;
    let packages_checked = site_packages.iter().count();

    if matches!(output_format, ReportOutputFormat::Text) {
        let s = if packages_checked == 1 { "" } else { "s" };
        writeln!(
            printer.stderr(),
            "{}",
            format!(
                "Checked {} {}",
                format!("{packages_checked} package{s}").bold(),
                format!("in {}", elapsed(start.elapsed())).dimmed()
            )
            .dimmed()
        )?;
    }

    // Determine the markers and tags to use for resolution.
    let markers = resolution_markers(python_version, python_platform, environment.interpreter());
    let tags = resolution_tags(python_version, python_platform, environment.interpreter())?;

    // Run the diagnostics.
    let diagnostics = site_packages.diagnostics(&markers, &tags, dependency_metadata)?;
    let report = Report::new(
        &environment,
        &markers,
        python_platform,
        packages_checked,
        diagnostics,
    );
    report.render(output_format, writer)?;
    Ok(report.exit_status())
}
