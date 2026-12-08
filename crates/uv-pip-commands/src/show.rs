use std::borrow::Cow;
use std::fmt::Write;

use anyhow::Result;
use itertools::Itertools;
use owo_colors::OwoColorize;
use rustc_hash::FxHashMap;
use tracing::debug;

use uv_cache::Cache;
use uv_distribution_types::{DependencyMetadata, Diagnostic, InstalledDistError, Name};
use uv_fs::Simplified;
use uv_installer::SitePackages;
use uv_normalize::PackageName;
use uv_pypi_types::DescriptiveMetadata;
use uv_python_discovery::find_environment;
use uv_python_types::{
    EnvironmentPreference, Prefix, PythonArchitecture, PythonPreference, PythonRequest, Target,
};

use crate::reporters::report_target_environment;
use uv_command_support::ExitStatus;
use uv_command_support::Printer;

/// Show information about one or more installed packages.
pub fn pip_show(
    python_arch: Option<PythonArchitecture>,
    packages: Vec<PackageName>,
    strict: bool,
    dependency_metadata: &DependencyMetadata,
    python: Option<&str>,
    system: bool,
    target: Option<Target>,
    prefix: Option<Prefix>,
    files: bool,
    cache: &Cache,
    printer: Printer,
) -> Result<ExitStatus> {
    if packages.is_empty() {
        {
            writeln!(
                printer.stderr(),
                "{}{} Please provide a package name or names.",
                "warning".yellow().bold(),
                ":".bold(),
            )?;
        }
        return Ok(ExitStatus::Failure);
    }

    // Detect the current Python interpreter.
    let environment = find_environment(
        &python.map(PythonRequest::parse).unwrap_or_default(),
        EnvironmentPreference::from_system_flag(system, false),
        PythonPreference::default().with_system_flag(system),
        python_arch,
        cache,
    )?;

    // Apply any `--target` or `--prefix` directories.
    let environment = if let Some(target) = target {
        debug!(
            "Using `--target` directory at `{}`",
            target.root().user_display()
        );
        environment.with_target(target)?
    } else if let Some(prefix) = prefix {
        debug!(
            "Using `--prefix` directory at `{}`",
            prefix.root().user_display()
        );
        environment.with_prefix(prefix)?
    } else {
        environment
    };

    report_target_environment(&environment, cache, printer)?;

    // Build the installed index.
    let site_packages = SitePackages::from_environment(&environment)?;

    // Determine the markers used to evaluate dependencies.
    let markers = environment.interpreter().to_resolver_marker_environment();

    let mut missing = Vec::new();
    let mut required_by = FxHashMap::default();
    for name in packages {
        if site_packages.get_packages(&name).is_empty() {
            missing.push(name);
        } else {
            required_by.insert(name, Vec::new());
        }
    }

    if !missing.is_empty() {
        missing.sort_unstable();
        missing.dedup();
        writeln!(
            printer.stderr(),
            "{}{} Package(s) not found for: {}",
            "warning".yellow().bold(),
            ":".bold(),
            missing.iter().join(", ").bold()
        )?;
    }

    // Like `pip`, if no packages were found, return a failure.
    if required_by.is_empty() {
        return Ok(ExitStatus::Failure);
    }

    // Every installed version can contribute consumers. Read the descriptive fields
    // alongside the requirements for distributions that will be displayed.
    let mut distributions = Vec::with_capacity(required_by.len());
    for installed in site_packages.iter() {
        let metadata = if required_by.contains_key(installed.name()) {
            let (description, metadata) =
                optional_metadata(installed.inspect_metadata())?.unwrap_or_default();
            distributions.push((installed, description, metadata));
            metadata
        } else {
            optional_metadata(installed.read_metadata())?
        };
        let Some(metadata) = metadata else {
            continue;
        };
        for requirement in &metadata.requires_dist {
            if &requirement.name != installed.name()
                && let Some(consumers) = required_by.get_mut(&requirement.name)
                && requirement.evaluate_markers(&markers, &[])
            {
                consumers.push(installed.name());
            }
        }
    }
    for consumers in required_by.values_mut() {
        consumers.sort_unstable();
        consumers.dedup();
    }

    // Keep discovery order for versions of the same package.
    distributions.sort_by_key(|(dist, _, _)| dist.name());
    for (i, (distribution, description, metadata)) in distributions.iter().enumerate() {
        if i > 0 {
            // Print a separator between packages.
            writeln!(printer.stdout(), "---")?;
        }

        // Print the name, version, and location (e.g., the `site-packages` directory).
        writeln!(printer.stdout(), "Name: {}", distribution.name())?;
        writeln!(printer.stdout(), "Version: {}", distribution.version())?;
        show_description(&mut printer.stdout(), description)?;
        let location = distribution
            .install_path()
            .parent()
            .expect("package path is not root");
        writeln!(
            printer.stdout(),
            "Location: {}",
            display_path(&location.simplified().to_string_lossy())
        )?;

        if let Some(path) = distribution
            .as_editable()
            .and_then(|url| url.to_file_path().ok())
        {
            writeln!(
                printer.stdout(),
                "Editable project location: {}",
                display_path(&path.simplified().to_string_lossy())
            )?;
        }

        if let Some(metadata) = metadata {
            let requires = metadata
                .requires_dist
                .iter()
                .filter(|req| req.evaluate_markers(&markers, &[]))
                .map(|req| &req.name)
                .sorted_unstable()
                .dedup()
                .collect_vec();
            write_dependencies(&mut printer.stdout(), "Requires", &requires)?;
        }
        write_dependencies(
            &mut printer.stdout(),
            "Required-by",
            &required_by[distribution.name()],
        )?;

        if files {
            let paths = distribution.read_file_list()?;
            writeln!(printer.stdout(), "Files:")?;
            if let Some(paths) = paths {
                for path in paths {
                    writeln!(printer.stdout(), "  {}", display_path(&path))?;
                }
            } else {
                writeln!(
                    printer.stdout(),
                    "Cannot locate RECORD or installed-files.txt"
                )?;
            }
        }
    }

    // Validate that the environment is consistent.
    if strict {
        let tags = environment.interpreter().tags()?;
        for diagnostic in site_packages.diagnostics(&markers, tags, dependency_metadata)? {
            writeln!(
                printer.stderr(),
                "{}{} {}",
                "warning".yellow().bold(),
                ":".bold(),
                diagnostic.message().bold()
            )?;
        }
    }

    Ok(ExitStatus::Success)
}

/// A distribution can be discoverable by its filename even when its metadata is absent or invalid.
fn optional_metadata<T>(
    metadata: Result<T, InstalledDistError>,
) -> Result<Option<T>, InstalledDistError> {
    match metadata {
        Ok(metadata) => Ok(Some(metadata)),
        Err(InstalledDistError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(InstalledDistError::MetadataParse { .. } | InstalledDistError::PkgInfoParse { .. }) => {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Keep each path on its own line even when a filename contains control characters.
fn display_path(path: &str) -> Cow<'_, str> {
    if path
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        Cow::Owned(format!("{path:?}"))
    } else {
        Cow::Borrowed(path)
    }
}

fn show_description(writer: &mut impl Write, metadata: &DescriptiveMetadata) -> std::fmt::Result {
    for (name, value) in [
        ("Summary", metadata.summary.as_deref()),
        (
            "Home-page",
            metadata.home_page.as_ref().map(|url| url.as_url().as_str()),
        ),
        ("Author", metadata.author.as_deref()),
        ("Author-email", metadata.author_email.as_deref()),
    ] {
        write_field(writer, name, value)?;
    }
    if !write_field(
        writer,
        "License-Expression",
        metadata.license_expression.as_deref(),
    )? {
        write_field(writer, "License", metadata.license.as_deref())?;
    }
    Ok(())
}

/// Strip terminal escapes and keep metadata values on one line.
fn write_field(
    writer: &mut impl Write,
    name: &str,
    value: Option<&str>,
) -> Result<bool, std::fmt::Error> {
    let Some(value) = value else {
        return Ok(false);
    };
    let value = anstream::adapter::strip_str(value)
        .to_string()
        .replace(char::is_control, " ");
    let value = value.split_whitespace().join(" ");
    if value.is_empty() {
        return Ok(false);
    }
    writeln!(writer, "{name}: {value}")?;
    Ok(true)
}

fn write_dependencies(
    writer: &mut impl Write,
    label: &str,
    names: &[&PackageName],
) -> std::fmt::Result {
    if names.is_empty() {
        writeln!(writer, "{label}:")
    } else {
        writeln!(writer, "{label}: {}", names.iter().format(", "))
    }
}
