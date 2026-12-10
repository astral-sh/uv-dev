use std::collections::BTreeSet;
use std::fmt::Write;
use std::str::FromStr;
use uv_dispatch::PlatformState;
use uv_distribution_types::RequirementScope;
use uv_python_discovery::PythonDownloadReporter;

use anyhow::{Result, bail};
use owo_colors::OwoColorize;
use tracing::{debug, trace};

use uv_cache::{Cache, Refresh};
use uv_cache_info::Timestamp;
use uv_client::{BaseClientBuilder, RegistryClient, RegistryClientBuilder};
use uv_configuration::{
    Concurrency, Constraints, DependencyMode, DependencyModifiers, Excludes, GitLfsSetting,
    HashCheckingMode, Override, Overrides, Reinstall, TargetTriple, Upgrade,
};
use uv_distribution::LoweredExtraBuildDependencies;
use uv_distribution_types::{
    IndexCapabilities, NameRequirementSpecification, Requirement, RequirementSource,
    UnresolvedRequirementSpecification,
};
use uv_installer::{BuildSettings, InstallationStrategy, SatisfiesResult, SitePackages};
use uv_normalize::PackageName;
use uv_pep440::{VersionSpecifier, VersionSpecifiers};
use uv_pep508::MarkerTree;
use uv_preview::{Preview, PreviewFeature};
use uv_python_discovery::ConfigDiscovery;
use uv_python_discovery::PythonInstallation;
use uv_python_interpreter::{Interpreter, PythonEnvironment};
use uv_python_types::{
    EnvironmentPreference, PythonArchitecture, PythonDownloads, PythonPreference, PythonRequest,
};
use uv_requirements::{RequirementsSource, RequirementsSpecification};
use uv_settings::{PythonInstallMirrors, ResolverInstallerOptions, ToolOptions};
use uv_tool::{InstalledTools, Tool};
use uv_types::{HashStrategy, SourceTreeEditablePolicy};
use uv_warnings::{warn_user, warn_user_once, warn_user_with_chain};
use uv_workspace::WorkspaceCache;

use uv_lock_operations::LockValidationError;

use crate::common::{
    ToolLock, ToolPython, ValidatedToolLock, commit_tool, executable_dependencies,
    finalize_tool_install, refine_interpreter, tool_environment_spec,
};
use crate::error::ToolLockError;
use crate::requirements::resolve_names;
use crate::transaction::ToolTransaction;
use crate::{Target, ToolRequest};
use uv_command_support::{ExitStatus, Printer, UvError};
use uv_environment_operations::{
    EnvironmentError, EnvironmentPlan, EnvironmentResolution, EnvironmentSpecification,
    resolve_environment, sync_environment,
};
use uv_install_operations::loggers::DefaultInstallLogger;
use uv_resolve_operations as operations;
use uv_resolve_operations::latest::LatestClient;
use uv_resolve_operations::loggers::{DefaultResolveLogger, SummaryResolveLogger};
use uv_resolve_operations::{resolution_markers, resolution_tags};
use uv_settings::{ResolverInstallerSettings, ResolverSettings};

/// Install a tool.
pub async fn install(
    package: String,
    editable: bool,
    from: Option<String>,
    with: &[RequirementsSource],
    constraints: &[RequirementsSource],
    overrides: &[RequirementsSource],
    excludes: &[RequirementsSource],
    build_constraints: &[RequirementsSource],
    entrypoints: &[PackageName],
    lfs: GitLfsSetting,
    python: Option<String>,
    python_platform: Option<TargetTriple>,
    install_mirrors: PythonInstallMirrors,
    force: bool,
    options: ResolverInstallerOptions,
    settings: ResolverInstallerSettings,
    client_builder: BaseClientBuilder<'_>,
    python_preference: PythonPreference,
    python_arch: Option<PythonArchitecture>,
    python_downloads: PythonDownloads,
    installer_metadata: bool,
    concurrency: Concurrency,
    config_discovery: ConfigDiscovery,
    cache: Cache,
    refresh: Refresh,
    workspace_cache: &WorkspaceCache,
    printer: Printer,
    preview: Preview,
) -> Result<ExitStatus> {
    let tool_locks = preview.is_enabled(PreviewFeature::ToolInstallLocks);
    if settings.resolver.torch_backend.is_some() {
        warn_user_once!(
            "The `--torch-backend` option is experimental and may change without warning."
        );
    }

    let reporter = PythonDownloadReporter::single(printer);

    // Initialize any shared state.
    let state = PlatformState::default();

    // Parse the input requirement.
    let request = ToolRequest::parse(&package, from.as_deref())?;

    let unresolved_target_requirements = match &request {
        ToolRequest::Package {
            target: Target::Unspecified(requirement),
            ..
        } => {
            let source = if editable {
                RequirementsSource::from_editable(requirement)?
            } else {
                RequirementsSource::from_package(requirement)?
            };
            Some(
                RequirementsSpecification::from_source(&source, &client_builder)
                    .await?
                    .requirements,
            )
        }
        _ => None,
    };

    let tool_python = ToolPython::from_request(
        python.as_deref().map(PythonRequest::parse),
        unresolved_target_requirements
            .as_ref()
            .and_then(|requirements| requirements.first())
            .map(|requirement| &requirement.requirement),
        config_discovery,
        lfs,
        state.git(),
        &client_builder,
        &cache,
    )
    .await?;
    let explicit_python_request = tool_python.is_explicit();
    let python_request = tool_python.python_request;

    // Pre-emptively identify a Python interpreter. We need an interpreter to resolve any unnamed
    // requirements, even if we end up using a different interpreter for the tool install itself.
    let interpreter = PythonInstallation::find_or_download(
        python_request.as_ref(),
        EnvironmentPreference::OnlySystem,
        python_preference,
        python_arch,
        python_downloads,
        &client_builder,
        &cache,
        Some(&reporter),
        install_mirrors.mirrors(),
        install_mirrors.python_downloads_json_url.as_deref(),
    )
    .await?
    .into_interpreter();

    let receipt_build_constraints =
        operations::read_constraints(build_constraints, &client_builder).await?;
    let build_constraints =
        Constraints::from_specifications(receipt_build_constraints.iter().cloned());

    // If the user passed, e.g., `ruff@latest`, refresh the cache.
    let refresh = if request.is_latest() {
        refresh.combine(Refresh::All(Timestamp::now()))
    } else {
        refresh
    };
    let cache = cache.with_refresh(refresh.clone());

    // Resolve the `--from` requirement.
    let requirement = match &request {
        // Ex) `ruff`
        ToolRequest::Package {
            executable,
            target: Target::Unspecified(from),
        } => {
            let requirements = unresolved_target_requirements.clone().ok_or_else(|| {
                anyhow::anyhow!("Expected parsed requirements for unresolved target `{from}`")
            })?;

            // If the user provided an executable name, verify that it matches the `--from` requirement.
            let executable = if let Some(executable) = executable {
                let Ok(executable) = PackageName::from_str(executable) else {
                    bail!(
                        "Package requirement (`{from}`) provided with `--from` conflicts with install request (`{executable}`)",
                        from = from.cyan(),
                        executable = executable.cyan()
                    )
                };
                Some(executable)
            } else {
                None
            };

            let requirement = resolve_names(
                requirements,
                &interpreter,
                &settings.resolver,
                &build_constraints,
                &client_builder,
                &state,
                &concurrency,
                &cache,
                workspace_cache,
                printer,
                preview,
                lfs,
            )
            .await?
            .pop()
            .unwrap();

            // Determine if it's an entirely different package (e.g., `uv install foo --from bar`).
            if let Some(executable) = executable {
                if requirement.name != executable {
                    bail!(
                        "Package name (`{}`) provided with `--from` does not match install request (`{}`)",
                        requirement.name.cyan(),
                        executable.cyan()
                    );
                }
            }

            requirement
        }
        // Ex) `ruff@0.6.0`
        ToolRequest::Package {
            target: Target::Version(.., name, extras, version),
            ..
        } => {
            if editable {
                bail!("`--editable` is only supported for local packages");
            }

            Requirement {
                name: name.clone(),
                extras: extras.clone(),
                groups: Box::new([]),
                marker: MarkerTree::default(),
                source: RequirementSource::Registry {
                    specifier: VersionSpecifiers::from(VersionSpecifier::equals_version(
                        version.clone(),
                    )),
                    index: None,
                    conflict: None,
                },
                scope: RequirementScope::Global,
                origin: None,
            }
        }
        // Ex) `ruff@latest`
        ToolRequest::Package {
            target: Target::Latest(.., name, extras),
            ..
        } => {
            if editable {
                bail!("`--editable` is only supported for local packages");
            }

            Requirement {
                name: name.clone(),
                extras: extras.clone(),
                groups: Box::new([]),
                marker: MarkerTree::default(),
                source: RequirementSource::Registry {
                    specifier: VersionSpecifiers::empty(),
                    index: None,
                    conflict: None,
                },
                scope: RequirementScope::Global,
                origin: None,
            }
        }
        // Ex) `python`
        ToolRequest::Python { .. } => {
            bail!(
                "Cannot install Python with `{}`. Did you mean to use `{}`?",
                "uv tool install".cyan(),
                "uv python install".cyan(),
            );
        }
    };

    // For `@latest`, fetch the latest version and create a constraint.
    let latest = if let ToolRequest::Package {
        target: Target::Latest(_, name, _),
        ..
    } = &request
    {
        // Build the registry client to fetch the latest version.
        let client = RegistryClientBuilder::new(
            client_builder
                .clone()
                .keyring(settings.resolver.keyring_provider),
            cache.clone(),
        )
        .index_locations(settings.resolver.index_locations.clone())
        .index_strategy(settings.resolver.index_strategy)
        .markers(interpreter.markers())
        .platform(interpreter.platform())
        .build()?;

        // Initialize the capabilities.
        let capabilities = IndexCapabilities::default();
        let download_concurrency = concurrency.downloads_semaphore.clone();

        // Initialize the client to fetch the latest version.
        let latest_client = LatestClient {
            client: &client,
            capabilities: &capabilities,
            prerelease: &settings.resolver.prerelease,
            exclude_newer: &settings.resolver.exclude_newer,
            index_locations: &settings.resolver.index_locations,
            tags: None,
            requires_python: None,
        };

        // Fetch the latest version.
        if let Some(dist_filename) = latest_client
            .find_latest(name, None, &download_concurrency)
            .await?
        {
            let version = dist_filename.version().clone();
            debug!("Resolved `{name}@latest` to `{name}=={version}`");

            // The constraint pins the version during resolution to prevent backtracking.
            Some(Requirement {
                name: name.clone(),
                extras: vec![].into_boxed_slice(),
                groups: Box::new([]),
                marker: MarkerTree::default(),
                source: RequirementSource::Registry {
                    specifier: VersionSpecifiers::from(VersionSpecifier::equals_version(version)),
                    index: None,
                    conflict: None,
                },
                scope: RequirementScope::Global,
                origin: None,
            })
        } else {
            None
        }
    } else {
        None
    };

    let package_name = &requirement.name;

    // If the user passed, e.g., `ruff@latest`, we need to mark it as upgradable.
    let settings = if request.is_latest() {
        ResolverInstallerSettings {
            resolver: ResolverSettings {
                upgrade: Upgrade::package(package_name.clone()).combine(settings.resolver.upgrade),
                ..settings.resolver
            },
            ..settings
        }
    } else {
        settings
    };

    // If the user passed `--force`, it implies `--reinstall-package <from>`.
    let settings = if force {
        ResolverInstallerSettings {
            reinstall: Reinstall::package(package_name.clone()).combine(settings.reinstall),
            ..settings
        }
    } else {
        settings
    };

    // Read the `--with` requirements.
    let spec = RequirementsSpecification::from_sources(
        with,
        constraints,
        overrides,
        excludes,
        None,
        &client_builder,
    )
    .await?;

    // Resolve the `--from` and `--with` requirements.
    let requirements = {
        let mut requirements = Vec::with_capacity(1 + with.len());
        requirements.push(requirement.clone());
        requirements.extend(
            resolve_names(
                spec.requirements.clone(),
                &interpreter,
                &settings.resolver,
                &build_constraints,
                &client_builder,
                &state,
                &concurrency,
                &cache,
                workspace_cache,
                printer,
                preview,
                lfs,
            )
            .await?,
        );
        requirements
    };

    // Explicit local directory requirements should always be rebuilt and reinstalled, matching
    // `uv pip install`. At this point, all unnamed requirements have been resolved to package names,
    // including any requirements provided via `--with`.
    let explicit_local_packages = requirements
        .iter()
        .filter(|requirement| {
            requirement.origin.is_none()
                && matches!(requirement.source, RequirementSource::Directory { .. })
        })
        .map(|requirement| requirement.name.clone())
        .collect::<Vec<_>>();
    let (settings, cache) = if explicit_local_packages.is_empty() {
        (settings, cache)
    } else {
        let reinstall = explicit_local_packages
            .into_iter()
            .fold(Reinstall::None, |reinstall, package_name| {
                reinstall.with_package(package_name)
            })
            .combine(settings.reinstall);
        let cache = cache.with_refresh(refresh.clone().combine(Refresh::from(reinstall.clone())));
        (
            ResolverInstallerSettings {
                reinstall,
                ..settings
            },
            cache,
        )
    };

    // Resolve the constraints.
    let receipt_constraints = spec
        .constraints
        .into_iter()
        .map(|constraint| constraint.requirement)
        .collect::<Vec<_>>();

    // Resolve the overrides.
    let receipt_overrides = resolve_names(
        spec.overrides,
        &interpreter,
        &settings.resolver,
        &build_constraints,
        &client_builder,
        &state,
        &concurrency,
        &cache,
        workspace_cache,
        printer,
        preview,
        lfs,
    )
    .await?;

    // Resolve the excludes.
    let receipt_excludes = spec.excludes.clone();

    // Convert to tool options.
    let options = ToolOptions::from_options(options, &settings.resolver.index_locations);
    let lock_overrides = receipt_overrides
        .iter()
        .cloned()
        .map(Override::Requirement)
        .chain(spec.override_dependencies.iter().cloned())
        .collect::<Vec<_>>();
    let lock_manifest = ToolLock::manifest(
        &requirements,
        &receipt_constraints,
        lock_overrides.iter().cloned(),
        &receipt_excludes,
        &receipt_build_constraints,
        &settings.resolver.dependency_metadata,
    );

    let installed_tools = InstalledTools::from_settings()?.init()?;
    let _lock = installed_tools.lock().await?;
    let tool_dir = installed_tools.tool_dir(package_name);

    let existing_tool_receipt = match installed_tools.get_tool_receipt(package_name) {
        Ok(receipt) => receipt,
        Err(err)
            if matches!(err, uv_tool::Error::ReceiptRead(..))
                || err
                    .as_io_error()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::InvalidData) =>
        {
            warn_user!(
                "Replacing existing `{}` with invalid receipt",
                package_name.cyan()
            );
            None
        }
        Err(err) => return Err(err.into()),
    };

    let existing_environment = if force || existing_tool_receipt.is_none() {
        None
    } else {
        installed_tools
            .get_environment(package_name, &cache)?
            .filter(|environment| {
                existing_environment_usable(
                    environment.environment(),
                    &interpreter,
                    package_name,
                    explicit_python_request,
                    &settings,
                    existing_tool_receipt.as_ref(),
                    printer,
                )
            })
    };

    let dependencies = entrypoints
        .iter()
        .filter(|package| *package != package_name)
        .cloned()
        .collect::<BTreeSet<_>>();
    // Switching between `--with` and `--with-executables-from` can change
    // which commands to publish without changing any requirements.
    let same_exports = existing_tool_receipt
        .as_ref()
        .is_some_and(|receipt| executable_dependencies(package_name, receipt) == dependencies);
    if let Some(environment) = existing_environment.as_ref().filter(|_| {
        same_exports
            && !request.is_latest()
            && settings.reinstall.is_none()
            && settings.resolver.upgrade.is_none()
    }) {
        if let Some(tool_receipt) = existing_tool_receipt.as_ref() {
            if !tool_locks
                && requirements == tool_receipt.requirements()
                && receipt_constraints == tool_receipt.constraints()
                && receipt_overrides == tool_receipt.overrides()
                && receipt_excludes == tool_receipt.excludes()
                && receipt_build_constraints == tool_receipt.build_constraints()
            {
                let ResolverInstallerSettings {
                    resolver:
                        ResolverSettings {
                            config_setting,
                            config_settings_package,
                            dependency_metadata,
                            extra_build_dependencies,
                            extra_build_variables,
                            ..
                        },
                    ..
                } = &settings;

                // Lower the extra build dependencies, if any.
                let extra_build_requires = LoweredExtraBuildDependencies::from_non_lowered(
                    extra_build_dependencies.clone(),
                )
                .into_inner();

                // Determine the markers and tags to use for the resolution. We use the existing
                // environment for markers here — above we filter the environment to `None` if
                // `existing_environment_usable` is `false`, so we've determined it's valid.
                let markers = resolution_markers(
                    None,
                    python_platform.as_ref(),
                    environment.environment().interpreter(),
                );
                let tags = resolution_tags(
                    None,
                    python_platform.as_ref(),
                    environment.environment().interpreter(),
                )?;

                // Check if the installed packages meet the requirements.
                let site_packages = SitePackages::from_environment(environment.environment())?;
                // This fast path only validates the explicitly requested requirements. It can miss
                // editable-mode drift for implicit workspace members.
                let already_installed = matches!(
                    site_packages.satisfies_requirements(
                        requirements.iter(),
                        receipt_constraints.iter().chain(latest.iter()),
                        &DependencyModifiers::new(
                            Overrides::from_requirements(receipt_overrides.clone()),
                            Excludes::from_entries(receipt_excludes.iter().cloned()),
                        ),
                        dependency_metadata,
                        DependencyMode::Transitive,
                        InstallationStrategy::Permissive,
                        &markers,
                        &tags,
                        Some(BuildSettings {
                            config_settings: config_setting,
                            config_settings_package,
                            extra_build_requires: &extra_build_requires,
                            extra_build_variables,
                        }),
                    ),
                    Ok(SatisfiesResult::Fresh { .. })
                );
                if already_installed {
                    // Then we're done! Though we might need to update the receipt.
                    if *tool_receipt.options() != options {
                        installed_tools.add_tool_receipt(
                            package_name,
                            tool_receipt.clone().with_options(options),
                        )?;
                    }

                    writeln!(
                        printer.stderr(),
                        "`{}` is already installed",
                        requirement.cyan()
                    )?;

                    return Ok(ExitStatus::Success);
                }
            }
        }
    }

    // Create a `RequirementsSpecification` from the resolved requirements, to avoid re-resolving.
    let spec = RequirementsSpecification {
        requirements: requirements
            .iter()
            .cloned()
            .map(UnresolvedRequirementSpecification::from)
            .collect(),
        constraints: receipt_constraints
            .iter()
            .cloned()
            .chain(latest)
            .map(NameRequirementSpecification::from)
            .collect(),
        overrides: receipt_overrides
            .iter()
            .cloned()
            .map(UnresolvedRequirementSpecification::from)
            .collect(),
        excludes: receipt_excludes.clone(),
        ..spec
    };

    let existing = existing_environment.is_some();
    let installed = existing_environment
        .as_ref()
        .map(|environment| SitePackages::from_environment(environment.environment()))
        .transpose()?;
    let interpreter = existing_environment
        .as_ref()
        .map_or(interpreter, |environment| {
            environment.environment().interpreter().clone()
        });
    let mut transaction = ToolTransaction::default();
    if let Some(environment) = &existing_environment {
        transaction.prepare_shared_builds(
            environment.environment(),
            &settings.resolver.build_isolation,
        )?;
    }
    let mut existing_tool_lock = if tool_locks && existing_tool_receipt.is_some() {
        if let Some(lock) = ToolLock::read(&tool_dir).map_err(UvError::user)? {
            match Box::pin(lock.validate(
                &requirements,
                &receipt_constraints,
                &lock_overrides,
                &receipt_excludes,
                &build_constraints,
                &refresh,
                &interpreter,
                &settings.resolver,
                &client_builder,
                &state,
                &concurrency,
                &cache,
                workspace_cache,
                printer,
                preview,
            ))
            .await
            {
                Ok(lock) => Some(lock),
                Err(ToolLockError::Validation(LockValidationError::Lock(err)))
                    if err.is_resolution()
                        || err.is_no_build()
                        || err.is_dynamic_version_scope() =>
                {
                    return Err(err.into());
                }
                Err(err) => {
                    warn_user_with_chain!(
                        anyhow::Error::from(err)
                            .context("Failed to validate existing tool lock")
                            .as_ref()
                    );
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    let resolution_scope = if tool_locks {
        EnvironmentResolution::Universal
    } else if let Some(installed) = &installed {
        EnvironmentResolution::Update {
            installed,
            reinstall: &settings.reinstall,
        }
    } else {
        EnvironmentResolution::Specific
    };
    let satisfied_tool_lock = existing_tool_lock
        .take_if(|lock| lock.is_satisfied())
        .map(ValidatedToolLock::into_lock);
    let registry_client = |interpreter: &Interpreter| {
        resolution_scope.registry_client(
            interpreter,
            python_platform.as_ref(),
            &settings.resolver,
            &client_builder,
            &cache,
        )
    };
    let mut client = registry_client(&interpreter).map_err(UvError::from)?;
    let (resolution, interpreter, tool_lock) = if let Some(tool_lock) = satisfied_tool_lock {
        let resolution = tool_lock.to_resolution(
            Some(package_name),
            &interpreter,
            python_platform.as_ref(),
            &settings.resolver.build_options,
        )?;
        (resolution, interpreter, Some(tool_lock))
    } else {
        let spec = if tool_locks {
            tool_environment_spec(
                spec,
                existing_tool_lock
                    .as_ref()
                    .and_then(|lock| lock.preference()),
                installed.as_ref(),
            )
        } else {
            EnvironmentSpecification::from(spec)
        };

        let resolve = async |interpreter: &Interpreter, client: &RegistryClient| {
            resolve_environment(
                spec.clone(),
                resolution_scope,
                interpreter,
                python_platform.as_ref(),
                SourceTreeEditablePolicy::Tool,
                build_constraints.clone(),
                &settings.resolver,
                client,
                &state,
                if tool_locks && existing {
                    Box::new(SummaryResolveLogger)
                } else {
                    Box::new(DefaultResolveLogger)
                },
                &concurrency,
                &cache,
                workspace_cache,
                printer,
                preview,
            )
            .await
        };

        let (resolution, interpreter) = match resolve(&interpreter, &client).await {
            Ok(resolution) => (resolution, interpreter),
            // For a new environment, try another interpreter that satisfies
            // the tool's `requires-python` constraint.
            Err(EnvironmentError::Resolve(err)) if !existing => {
                let Some(interpreter) = refine_interpreter(
                    &interpreter,
                    python_request.as_ref(),
                    &err,
                    &client_builder,
                    &reporter,
                    &install_mirrors,
                    python_preference,
                    python_arch,
                    python_downloads,
                    &cache,
                )
                .await
                .ok()
                .flatten() else {
                    return Err(UvError::from(*err).into());
                };
                debug!(
                    "Re-resolving with Python {} (`{}`)",
                    interpreter.python_version(),
                    interpreter.sys_executable().display()
                );
                client = registry_client(&interpreter).map_err(UvError::from)?;
                let resolution = resolve(&interpreter, &client)
                    .await
                    .map_err(UvError::from)?;
                (resolution, interpreter)
            }
            Err(err) => return Err(UvError::from(err).into()),
        };

        if tool_locks {
            let tool_lock = ToolLock::from_resolution(
                &tool_dir,
                &resolution,
                &lock_manifest,
                &settings.resolver.index_locations,
            )?;
            let resolution = tool_lock.to_resolution(
                Some(package_name),
                &interpreter,
                python_platform.as_ref(),
                &settings.resolver.build_options,
            )?;
            (resolution, interpreter, Some(tool_lock))
        } else {
            (resolution.into(), interpreter, None)
        }
    };

    let hash_strategy = if tool_lock.is_some() {
        HashStrategy::from_resolution(&resolution, HashCheckingMode::Verify)?
    } else {
        HashStrategy::default()
    };
    let environment = if let Some(environment) = existing_environment {
        environment.into_environment()
    } else {
        transaction = ToolTransaction::replace(&tool_dir)?;
        installed_tools.create_environment(package_name, interpreter)?
    };
    let plan = EnvironmentPlan::new(
        &environment,
        &resolution,
        hash_strategy,
        transaction.installer_settings(&settings),
        python_platform.as_ref(),
        &cache,
    )?;
    if existing
        && tool_locks
        && same_exports
        && plan.is_empty()
        && !settings.compile_bytecode
        && !request.is_latest()
        && settings.reinstall.is_none()
        && settings.resolver.upgrade.is_none()
    {
        let Some(existing_tool_receipt) = existing_tool_receipt.as_ref() else {
            bail!("Expected an existing tool receipt");
        };
        let python = if explicit_python_request {
            python_request.clone()
        } else {
            existing_tool_receipt.python().clone()
        };
        commit_tool(
            transaction,
            &installed_tools,
            package_name,
            Tool::new(
                requirements.clone(),
                receipt_constraints.clone(),
                receipt_overrides.clone(),
                receipt_excludes.clone(),
                receipt_build_constraints.clone(),
                python,
                existing_tool_receipt.entrypoints().iter().cloned(),
                options.clone(),
            ),
            tool_lock.as_ref(),
        )?;
        writeln!(
            printer.stderr(),
            "`{}` is already installed",
            requirement.cyan()
        )?;
        return Ok(ExitStatus::Success);
    }

    if existing && !plan.is_empty() {
        transaction.backup_environment(&tool_dir)?;
    }
    if !tool_locks || !plan.is_empty() || settings.compile_bytecode {
        sync_environment(
            plan,
            SourceTreeEditablePolicy::Tool,
            build_constraints,
            &client,
            &state,
            Box::new(DefaultInstallLogger),
            installer_metadata,
            &concurrency,
            &cache,
            printer,
            preview,
        )
        .await
        .map_err(UvError::from)?;
    }

    let tool = Tool::new(
        requirements,
        receipt_constraints,
        receipt_overrides,
        receipt_excludes,
        receipt_build_constraints,
        if explicit_python_request {
            python_request
        } else {
            None
        },
        [],
        options,
    );
    let installed = finalize_tool_install(
        transaction,
        &environment,
        package_name,
        &dependencies,
        &installed_tools,
        existing_tool_receipt.as_ref(),
        tool,
        force,
        tool_lock.as_ref(),
        printer,
    )?;
    installed.report(package_name, printer)?;

    Ok(ExitStatus::Success)
}

fn existing_environment_usable(
    environment: &PythonEnvironment,
    interpreter: &Interpreter,
    package_name: &PackageName,
    explicit_python_request: bool,
    settings: &ResolverInstallerSettings,
    existing_tool_receipt: Option<&uv_tool::Tool>,
    printer: Printer,
) -> bool {
    // If the environment matches the interpreter, it's usable
    if environment.uses(interpreter) {
        trace!(
            "Existing interpreter matches the requested interpreter for `{}`: {}",
            package_name,
            environment.interpreter().sys_executable().display()
        );
        return true;
    }

    // If there was an explicit Python request that does not match, we'll invalidate the
    // environment.
    if explicit_python_request {
        let _ = writeln!(
            printer.stderr(),
            "Ignoring existing environment for `{}`: the requested Python interpreter does not match the environment interpreter",
            package_name.cyan(),
        );
        return false;
    }

    // Otherwise, invalidate the environment when this tool is being reinstalled and its
    // previous receipt did not pin a Python request. In that case, the reinstall should
    // follow the newly selected interpreter instead of reusing the old environment.
    if let Some(tool_receipt) = existing_tool_receipt
        && settings.reinstall.contains_package(package_name)
        && tool_receipt.python().is_none()
    {
        let _ = writeln!(
            printer.stderr(),
            "Ignoring existing environment for `{from}`: the Python interpreter does not match the environment interpreter",
            from = package_name.cyan(),
        );
        return false;
    }

    true
}
