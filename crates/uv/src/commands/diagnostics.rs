use std::sync::Arc;

use uv_errors::{Hinted, Hints};

use crate::commands::pip::install::ExternallyManagedError;
use crate::commands::project::ProjectError;
use crate::commands::project::add::AddDependencyError;
use crate::commands::project::remove::DependencyNotFoundError;
use crate::commands::project::run::RecursionLimitError;
use crate::commands::python::install::InvalidUpgradeRequestError;
use crate::commands::tool::NoExecutablesError;
use crate::commands::tool::run::{ToolRunScriptError, ToolRunUsageError};
use uv_build_commands::Error as BuildError;
use uv_command_support::Printer;

/// Resolve the presentation and advice carried by this error, including transparent owners.
fn diagnostic_for_error<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<uv_errors::Diagnostic<'a>> {
    let diagnostic =
        presentation_for_error(error).or_else(|| uv_publish_commands::diagnostic_for_error(error));
    let hints = hints_for_cause(error);
    if hints.iter().next().is_none() {
        diagnostic
    } else {
        Some(diagnostic.unwrap_or_default().with_hints(hints))
    }
}

/// Resolve the message owner when an operation transparently forwards an untyped error.
fn presentation_for_error<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<uv_errors::Diagnostic<'a>> {
    downcast::<uv_lock_operations::LockError>(error)
        .and_then(uv_lock_operations::diagnostic_for_error)
        .or_else(|| {
            downcast::<uv_python_discovery::PythonSelectionError>(error)
                .and_then(uv_python_discovery::PythonSelectionError::diagnostic)
        })
        .or_else(|| uv_distribution::diagnostic_for_error(error))
        .or_else(|| uv_resolver::diagnostic_for_error(error))
        .or_else(|| uv_command_support::diagnostic_for_error(error))
        .or_else(|| transparent_error(error).and_then(diagnostic_for_error))
}

/// Return the error whose message a transparent wrapper displays.
fn transparent_error<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a (dyn std::error::Error + 'static)> {
    fn wrapped<'a, T: uv_errors::TransparentError + 'static>(
        error: &'a (dyn std::error::Error + 'static),
    ) -> Option<&'a (dyn std::error::Error + 'static)> {
        downcast::<T>(error)?.transparent_error()
    }

    [
        wrapped::<uv_project_commands::ProjectError>,
        wrapped::<uv_lock_operations::LockError>,
        wrapped::<uv_environment_operations::EnvironmentError>,
        wrapped::<uv_resolve_operations::Error>,
        wrapped::<uv_install_operations::Error>,
        wrapped::<uv_installer::PlanError>,
        wrapped::<uv_resolver::ResolveError>,
        wrapped::<BuildError>,
        wrapped::<uv_build_frontend::Error>,
        wrapped::<uv_dispatch::BuildDispatchError>,
        wrapped::<uv_lock::LockError>,
        wrapped::<uv_python_discovery::PythonSelectionError>,
        wrapped::<uv_requirements::ScriptRequirementsError>,
        wrapped::<uv_requirements::Error>,
        wrapped::<uv_distribution::Error>,
        wrapped::<uv_distribution::MetadataError>,
        wrapped::<uv_distribution::LoweringError>,
    ]
    .into_iter()
    .find_map(|wrapped| wrapped(error))
    .or_else(|| downcast::<uv_types::AnyErrorBuild>(error).map(|source| &**source as _))
}

/// Format an error chain with the default user-facing hints and output settings.
pub(crate) fn write_error_chain(err: &anyhow::Error, printer: Printer) -> std::fmt::Result {
    uv_errors::write_error_chain_with_options(
        err.as_ref(),
        &Hints::none(),
        uv_errors::ErrorOptions::default()
            .with_format(printer.error_format())
            .with_diagnostic(diagnostic_for_error)
            .with_stream(printer.stderr_important()),
    )
}

/// Collect the hints associated with one concrete cause.
fn hints_for_cause(cause: &(dyn std::error::Error + 'static)) -> Hints<'static> {
    let mut hints = Hints::none();
    collect_hint::<AddDependencyError>(cause, &mut hints);
    collect_hint::<ToolRunUsageError>(cause, &mut hints);
    collect_hint::<uv_resolver::NoSolutionError>(cause, &mut hints);
    collect_hint::<uv_resolver::ResolveError>(cause, &mut hints);
    collect_hint::<uv_lock::LockError>(cause, &mut hints);
    collect_hint::<uv_lock::LockPreviewError>(cause, &mut hints);
    collect_hint::<uv_lock_operations::LockError>(cause, &mut hints);
    collect_hint::<uv_resolve_operations::Error>(cause, &mut hints);
    collect_hint::<uv_install_operations::Error>(cause, &mut hints);
    collect_hint::<ToolRunScriptError>(cause, &mut hints);
    collect_hint::<RecursionLimitError>(cause, &mut hints);
    collect_hint::<DependencyNotFoundError>(cause, &mut hints);
    collect_hint::<ProjectError>(cause, &mut hints);
    collect_hint::<uv_environment_operations::EnvironmentError>(cause, &mut hints);
    collect_hint::<uv_python_discovery::PythonSelectionError>(cause, &mut hints);
    collect_hint::<NoExecutablesError>(cause, &mut hints);
    collect_hint::<ExternallyManagedError>(cause, &mut hints);
    collect_hint::<InvalidUpgradeRequestError>(cause, &mut hints);
    collect_hint::<BuildError>(cause, &mut hints);
    collect_hint::<uv_globfilter::PortableGlobError>(cause, &mut hints);
    collect_hint::<uv_build_backend::Error>(cause, &mut hints);
    collect_hint::<uv_build_frontend::Error>(cause, &mut hints);
    collect_hint::<uv_types::AnyErrorBuild>(cause, &mut hints);
    collect_hint::<uv_dispatch::BuildDispatchError>(cause, &mut hints);
    collect_hint::<uv_python_discovery::Error>(cause, &mut hints);
    collect_hint::<uv_python_discovery::DiscoveryError>(cause, &mut hints);
    collect_hint::<uv_python_interpreter::PythonEnvironmentError>(cause, &mut hints);
    collect_hint::<uv_installer::IncompatibleWheelError>(cause, &mut hints);
    collect_hint::<uv_installer::PlanError>(cause, &mut hints);
    collect_hint::<uv_distribution::Error>(cause, &mut hints);
    collect_hint::<uv_distribution::MetadataError>(cause, &mut hints);
    collect_hint::<uv_python_interpreter::BrokenLink>(cause, &mut hints);
    collect_hint::<uv_lock::PylockTomlError>(cause, &mut hints);
    collect_hint::<uv_pip_commands::PylockResolutionError>(cause, &mut hints);
    collect_hint::<uv_requirements_txt::MakeEditableError>(cause, &mut hints);
    collect_hint::<uv_requirements::ScriptRequirementsError>(cause, &mut hints);
    collect_hint::<uv_python_interpreter::InterpreterError>(cause, &mut hints);
    collect_hint::<uv_workspace::pyproject::SourceError>(cause, &mut hints);
    collect_hint::<uv_distribution::LoweringError>(cause, &mut hints);
    collect_hint::<uv_virtualenv::Error>(cause, &mut hints);
    collect_hint::<uv_client::Error>(cause, &mut hints);
    #[cfg(not(feature = "self-update"))]
    collect_hint::<crate::ExternallyInstalledError>(cause, &mut hints);
    hints
}

/// A source chain can expose a boxed or shared error as its concrete type.
fn downcast<'a, T: std::error::Error + 'static>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a T> {
    error
        .downcast_ref::<T>()
        .or_else(|| error.downcast_ref::<Box<T>>().map(Box::as_ref))
        .or_else(|| error.downcast_ref::<Arc<T>>().map(Arc::as_ref))
}

/// If `cause` can be downcast to `T`, collect its hints.
fn collect_hint<T: Hinted + std::error::Error + 'static>(
    cause: &(dyn std::error::Error + 'static),
    hints: &mut Hints<'static>,
) {
    if let Some(inner) = downcast::<T>(cause) {
        hints.extend(inner.hints());
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use assert_fs::prelude::*;
    use insta::{assert_debug_snapshot, assert_snapshot};

    use uv_errors::{ErrorOptions, Hints, write_error_chain_with_options};
    use uv_fs::Simplified;
    use uv_lock_operations::LockError;
    use uv_project_commands::ProjectError;
    use uv_settings::{FilesystemOptions, LockedFlag, LockedSource};
    use uv_workspace::pyproject::PyProjectToml;

    use super::diagnostic_for_error;

    /// These errors have one actionable owner at the end of their cause chain.
    fn hints_for_error(error: &anyhow::Error) -> Vec<String> {
        let mut output = String::new();
        write_error_chain_with_options(
            error.as_ref(),
            &Hints::none(),
            ErrorOptions::default()
                .with_format(uv_errors::ErrorFormat::Json)
                .with_diagnostic(diagnostic_for_error)
                .with_stream(&mut output),
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_str(&output).unwrap();
        let (owner, wrappers) = json["errors"].as_array().unwrap().split_last().unwrap();
        assert!(
            wrappers
                .iter()
                .all(|wrapper| wrapper.get("hints").is_none()),
            "{json}"
        );
        owner["hints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hint| hint["message"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn settings_parse_error_retains_source() -> anyhow::Result<()> {
        let file = assert_fs::NamedTempFile::new("uv.toml")?;
        file.write_str(indoc::indoc! {r#"
            index-url = "https://user:first-secret@example.com/simple"
            preview-features = 123
            publish-url = "https://user:second-secret@example.com/legacy/"
        "#})?;
        let error = FilesystemOptions::from_file(file.path())
            .expect_err("invalid preview setting in test input");
        assert!(
            error
                .source()
                .expect("settings retain the original TOML cause")
                .is::<Box<toml::de::Error>>()
        );

        file.write_str("preview-features = []\n")?;
        let mut output = String::new();
        write_error_chain_with_options(
            &error,
            &Hints::none(),
            ErrorOptions::default()
                .with_diagnostic(diagnostic_for_error)
                .with_stream(&mut output),
        )?;
        let output = anstream::adapter::strip_str(&output);
        let display_path = regex::escape(&file.path().user_display().to_string());
        let filters = [(display_path.as_str(), "[CONFIG]")];
        insta::with_settings!({ filters => filters }, {
            assert_snapshot!(output, @"
            error: Failed to parse: [CONFIG]
              cause: invalid type: integer `123`, expected a boolean or a list of preview feature names
               --> [CONFIG]:2:20
                |
              2 | preview-features = 123
                |                    ^^^
            ");
        });
        Ok(())
    }

    #[test]
    fn pyproject_diagnostics_retain_parser_sources() {
        let error = uv_pypi_types::PyProjectToml::from_toml("123 - 456", "pyproject.toml")
            .expect_err("invalid TOML in test input");
        assert!(
            error
                .source()
                .expect("metadata retains the original syntax error")
                .is::<toml_edit::TomlError>()
        );
        assert!(diagnostic_for_error(&error).is_some());
        assert!(diagnostic_for_error(&Box::new(error)).is_some());

        let error =
            uv_pypi_types::PyProjectToml::from_toml("[project]\nname = 42\n", "pyproject.toml")
                .expect_err("invalid project name in test input");
        assert!(error.source().is_none());
        assert!(diagnostic_for_error(&error).is_some());

        let error = PyProjectToml::from_string("[project]\n".to_owned(), "pyproject.toml")
            .expect_err("missing project name in test input");
        assert!(error.source().is_none());
        assert!(diagnostic_for_error(&error).is_some());
        assert!(diagnostic_for_error(&Box::new(error)).is_some());
    }

    #[test]
    fn collects_source_hints_through_pyproject_errors() {
        let document = r#"
            [tool.uv.sources]
            demo = [
              { index = "windows", marker = "sys_platform == 'win32'" },
              { index = "default", marker = "python_version == '3.12'" },
            ]
        "#;
        let err = anyhow::Error::new(
            PyProjectToml::from_string(document.to_owned(), "pyproject.toml")
                .expect_err("overlapping markers"),
        );

        let hints = hints_for_error(&err);
        assert_debug_snapshot!(hints, @r#"
        [
            "restrict this marker to `python_full_version == '3.12.*' and sys_platform != 'win32'`",
        ]
        "#);
    }

    #[test]
    fn collects_lock_hints_through_context() {
        let error =
            LockError::LockFormat("uv.lock".into(), 3, LockedSource::Cli(LockedFlag::Check));

        // Command context retains the lockfile's regeneration hint.
        let error = anyhow::Error::new(error).context("Failed to check the lockfile");

        let hints = hints_for_error(&error);
        assert_debug_snapshot!(hints, @r#"
        [
            "To regenerate the lockfile, run `uv lock --refresh --preview-features lockfile-format-check`.",
        ]
        "#);
    }

    #[test]
    fn collects_lock_hints_through_project_errors() {
        let error =
            LockError::LockFormat("uv.lock".into(), 3, LockedSource::Cli(LockedFlag::Check));

        // Project and command context retain the lockfile's regeneration hint.
        let error =
            anyhow::Error::new(ProjectError::from(error)).context("Failed to check the lockfile");

        let hints = hints_for_error(&error);
        assert_debug_snapshot!(hints, @r#"
        [
            "To regenerate the lockfile, run `uv lock --refresh --preview-features lockfile-format-check`.",
        ]
        "#);
    }
}
