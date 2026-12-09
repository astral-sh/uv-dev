use std::{
    collections::{BTreeMap, BTreeSet, Bound},
    ffi::OsStr,
    fmt::Write,
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use itertools::Itertools;
use owo_colors::OwoColorize;
use thiserror::Error;
use tracing::debug;
use uv_cache::{Cache, Refresh};
use uv_client::{BaseClientBuilder, RegistryClientBuilder};
use uv_configuration::{
    BuildOptions, Concurrency, Constraints, DependencyGroupsWithDefaults, ExcludeDependency,
    ExtrasSpecification, GitLfsSetting, InstallOptions, Override, TargetTriple,
};
use uv_dispatch::{BuildDispatch, PlatformState};
use uv_distribution::{
    DistributionDatabase, LoweredExtraBuildDependencies, StaticMetadataDatabase,
};
use uv_distribution_types::{
    DependencyMetadata, HashOutput, IndexLocations, InstalledDist, Name,
    NameRequirementSpecification, Requirement, RequiresPython, Resolution, UnresolvedRequirement,
};
use uv_errors::{ErrorWithHints, Hinted, Hints};
use uv_fs::{CWD, Simplified};
use uv_git::GitResolver;
use uv_installer::SitePackages;
use uv_lock::{Installable, Lock, LockParseError, LockPreviewError, ResolverManifest};
use uv_normalize::{DefaultExtras, GroupName, PackageName};
use uv_pep440::{Version, VersionSpecifier, VersionSpecifiers};
use uv_preview::Preview;
use uv_pypi_types::Conflicts;
use uv_python_discovery::ConfigDiscovery;
use uv_python_discovery::PythonInstallation;
use uv_python_discovery::PythonVersionFile;
use uv_python_discovery::VersionFileDiscoveryOptions;
use uv_python_interpreter::{Interpreter, PythonEnvironment};
use uv_python_types::{
    EnvironmentPreference, PythonArchitecture, PythonDownloads, PythonPreference, PythonRequest,
    PythonVariant, VersionRequest,
};
use uv_requirements::RequirementsSpecification;
use uv_resolver::{FlatIndex, OptionsBuilder, Preference, ResolverOutput};
use uv_settings::PythonInstallMirrors;
use uv_shell::Shell;
use uv_tool::{InstalledTools, Tool, ToolEntrypoint, entrypoint_paths};
use uv_types::{BuildIsolation, HashStrategy, SourceTreeEditablePolicy};
use uv_warnings::warn_user_once;
use uv_workspace::WorkspaceCache;

use uv_resolve_operations::{Error as ResolveError, resolution_markers, resolution_tags};

/// An error raised when a tool package provides no executables.
#[derive(Debug, Error)]
pub enum NoExecutablesError {
    /// A dependency was requested as a source of tool executables.
    #[error("No executables are provided by package `{package}`")]
    Dependency { package: PackageName },
    /// The root package cannot be installed as a tool.
    #[error("No executables are provided by package `{package}`")]
    Root {
        package: PackageName,
        /// Executables found in dependencies of the package that match the package name.
        matching_dependency_packages: Vec<PackageName>,
    },
}

impl Hinted for NoExecutablesError {
    fn hints(&self) -> Hints<'_> {
        let mut hints = Hints::none();
        let (package, matching_dependency_packages) = match self {
            Self::Dependency { package } => {
                hints.push(format!(
                    "Use `--with {}` when installing the tool to include `{}` without exporting its executables",
                    package.cyan(),
                    package.cyan(),
                ));
                return hints;
            }
            Self::Root {
                package,
                matching_dependency_packages,
            } => (package, matching_dependency_packages),
        };

        match matching_dependency_packages.as_slice() {
            [] => {}
            [dep] => {
                let command = format!("uv tool install {dep}");
                hints.push(format!(
                    "An executable with the name `{}` is available via dependency `{}`.\n      Did you mean `{}`?",
                    package.cyan(),
                    dep.cyan(),
                    command.bold(),
                ));
            }
            deps => {
                let dep_list = deps
                    .iter()
                    .map(|dep| format!("- {}", dep.cyan()))
                    .join("\n");
                hints.push(format!(
                    "An executable with the name `{}` is available via the following dependencies:\n{dep_list}\n      Did you mean to install one of them instead?",
                    package.cyan(),
                ));
            }
        }
        hints
    }
}
use uv_command_support::Printer;
use uv_environment_operations::{EnvironmentSpecification, PreferenceLocation};
use uv_lock_operations::ValidatedLock;
use uv_python_discovery::PythonDownloadReporter;
use uv_python_discovery::PythonRequestSource;
use uv_settings::ResolverSettings;

use crate::error::ToolLockError;
use crate::ownership::owned_launchers;
use crate::transaction::ToolTransaction;

/// Return all packages which contain an executable with the given name.
pub(super) fn matching_packages(name: &str, site_packages: &SitePackages) -> Vec<InstalledDist> {
    site_packages
        .iter()
        .filter_map(|package| {
            entrypoint_paths(site_packages, package.name(), package.version())
                .ok()
                .and_then(|entrypoints| {
                    entrypoints
                        .iter()
                        .any(|entrypoint| {
                            entrypoint
                                .0
                                .strip_suffix(std::env::consts::EXE_SUFFIX)
                                .is_some_and(|stripped| stripped == name)
                        })
                        .then(|| package.clone())
                })
        })
        .collect()
}

/// The resolved Python request for a tool invocation.
#[derive(Debug, Clone)]
pub(super) struct ToolPython {
    /// The source of the Python request.
    source: PythonRequestSource,
    /// The selected Python request, computed by considering an explicit request, a global
    /// version file, and static `requires-python` metadata from the source requirement.
    pub(super) python_request: Option<PythonRequest>,
}

impl ToolPython {
    /// Determine the [`ToolPython`] request for a tool invocation.
    pub(super) async fn from_request(
        python_request: Option<PythonRequest>,
        requirement: Option<&UnresolvedRequirement>,
        config_discovery: ConfigDiscovery,
        lfs: GitLfsSetting,
        git_resolver: &GitResolver,
        client_builder: &BaseClientBuilder<'_>,
        cache: &Cache,
    ) -> Result<Self, io::Error> {
        let requires_python = if python_request.is_none() {
            match requirement {
                Some(requirement) => {
                    infer_requires_python_from_requirement(
                        requirement,
                        lfs,
                        git_resolver,
                        client_builder,
                        cache,
                    )
                    .await
                }
                None => None,
            }
        } else {
            None
        };

        let (source, python_request) = if let Some(request) = python_request {
            (PythonRequestSource::UserRequest, Some(request))
        } else if let Some(file) = PythonVersionFile::discover(
            &*CWD,
            &VersionFileDiscoveryOptions::default()
                .with_config_discovery(config_discovery)
                .with_no_local(true),
        )
        .await?
        .filter(|file| match (file.version(), requires_python.as_ref()) {
            (Some(request), Some(requires_python)) => {
                request.intersects_specifiers(requires_python.specifiers())
            }
            _ => true,
        }) {
            (
                PythonRequestSource::DotPythonVersion(file.clone()),
                file.version().cloned(),
            )
        } else {
            (
                PythonRequestSource::RequiresPython,
                requires_python.as_ref().and_then(|requires_python| {
                    PythonRequest::from_specifiers(requires_python.specifiers())
                }),
            )
        };

        if let Some(python_request) = python_request.as_ref() {
            debug!(
                "Using Python request `{}` from {source}",
                python_request.to_canonical_string()
            );
        }

        Ok(Self {
            source,
            python_request,
        })
    }

    /// Returns `true` if the selected request was explicitly provided by the user.
    pub(super) fn is_explicit(&self) -> bool {
        matches!(self.source, PythonRequestSource::UserRequest)
    }
}

/// Infer [`RequiresPython`] from a direct source requirement by reading its `pyproject.toml`.
///
/// Returns `None` when the requirement is not a directory or Git source, its metadata is not
/// statically available, or the Git source cannot be fetched.
async fn infer_requires_python_from_requirement(
    requirement: &UnresolvedRequirement,
    lfs: GitLfsSetting,
    git_resolver: &GitResolver,
    client_builder: &BaseClientBuilder<'_>,
    cache: &Cache,
) -> Option<RequiresPython> {
    let requirement = requirement
        .clone()
        .augment_requirement(None, None, None, lfs.into(), None);
    let source = requirement.source();

    match StaticMetadataDatabase::new(client_builder, git_resolver, cache)
        .requires_python(source.as_ref())
        .await
    {
        Ok(requires_python) => requires_python,
        Err(err) => {
            debug!(
                "Failed to infer `requires-python` from source requirement (`{requirement}`): {err}"
            );
            None
        }
    }
}

/// A universal lock for a tool environment.
pub(super) struct ToolLock {
    root: PathBuf,
    lock: Lock,
}

/// A tool lock validated against the current resolution inputs.
pub(super) struct ValidatedToolLock {
    lock: ToolLock,
    satisfied: bool,
    usable: bool,
}

impl ValidatedToolLock {
    /// Return whether the existing lock satisfies the current resolution inputs.
    pub(super) fn is_satisfied(&self) -> bool {
        self.satisfied
    }

    /// Return the lock as a resolver preference if its versions remain usable.
    pub(super) fn preference(&self) -> Option<&ToolLock> {
        self.usable.then_some(&self.lock)
    }

    /// Return the validated lock.
    pub(super) fn into_lock(self) -> ToolLock {
        self.lock
    }
}

impl ToolLock {
    /// Build the lock manifest for a tool environment.
    pub(super) fn manifest(
        requirements: &[Requirement],
        constraints: &[Requirement],
        overrides: impl IntoIterator<Item = Override<Requirement>>,
        excludes: &[ExcludeDependency],
        build_constraints: &[NameRequirementSpecification],
        dependency_metadata: &DependencyMetadata,
    ) -> ResolverManifest {
        ResolverManifest::new(
            std::iter::empty::<PackageName>(),
            requirements.iter().cloned(),
            constraints.iter().cloned(),
            overrides,
            excludes.iter().cloned(),
            build_constraints.iter().cloned(),
            std::iter::empty::<(GroupName, Vec<Requirement>)>(),
            dependency_metadata.values().cloned(),
        )
    }

    /// Build the lock for a tool environment.
    pub(super) fn from_resolution(
        root: &Path,
        resolution: &ResolverOutput,
        manifest: &ResolverManifest,
        index_locations: &IndexLocations,
    ) -> anyhow::Result<Self> {
        let manifest = manifest.clone().relative_to(root)?;
        let lock = Lock::from_resolution(
            resolution,
            manifest,
            root,
            Vec::new(),
            index_locations,
            false,
        )?;
        Ok(Self {
            root: root.to_path_buf(),
            lock,
        })
    }

    /// Read the lock for a tool, if one has been generated.
    pub(super) fn read(directory: &Path) -> Result<Option<Self>, LockPreviewError> {
        let path = directory.join("uv.lock");
        Ok(match fs_err::read_to_string(&path) {
            Ok(contents) => match Lock::from_toml(&contents) {
                Ok(lock) => Some(Self {
                    root: directory.to_path_buf(),
                    lock,
                }),
                Err(LockParseError::Preview(err)) => return Err(err),
                Err(err) => {
                    debug!(
                        "Ignoring invalid tool lock at `{}`: {err}",
                        path.user_display()
                    );
                    None
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => {
                debug!(
                    "Ignoring unreadable tool lock at `{}`: {err}",
                    path.user_display()
                );
                None
            }
        })
    }

    /// Write or remove the lock for a tool.
    fn write(directory: &Path, lock: Option<&Self>) -> anyhow::Result<()> {
        let path = directory.join("uv.lock");
        if let Some(lock) = lock {
            uv_fs::write_atomic_sync(&path, lock.lock.to_toml()?)?;
        } else {
            match fs_err::remove_file(path) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    /// Validate the lock against the current resolution inputs.
    #[expect(clippy::too_many_arguments)]
    pub(super) async fn validate(
        self,
        requirements: &[Requirement],
        constraints: &[Requirement],
        overrides: &[Override<Requirement>],
        excludes: &[ExcludeDependency],
        build_constraints: &Constraints,
        refresh: &Refresh,
        interpreter: &Interpreter,
        settings: &ResolverSettings,
        client_builder: &BaseClientBuilder<'_>,
        state: &PlatformState,
        concurrency: &Concurrency,
        cache: &Cache,
        workspace_cache: &WorkspaceCache,
        printer: Printer,
        preview: Preview,
    ) -> Result<ValidatedToolLock, ToolLockError> {
        let ResolverSettings {
            index_locations,
            index_strategy,
            keyring_provider,
            resolution,
            prerelease,
            fork_strategy,
            dependency_metadata,
            config_setting,
            config_settings_package,
            build_isolation,
            build_hash_checking,
            extra_build_dependencies,
            extra_build_variables,
            exclude_newer,
            link_mode,
            upgrade,
            build_options,
            sources,
            torch_backend: _,
            cuda_driver_version: _,
            amd_gpu_architecture: _,
        } = settings;

        let client = RegistryClientBuilder::new(
            client_builder.clone().keyring(*keyring_provider),
            cache.clone(),
        )
        .index_locations(index_locations.clone())
        .index_strategy(*index_strategy)
        .markers(interpreter.markers())
        .platform(interpreter.platform())
        .build()?;

        let environment;
        let build_isolation = match build_isolation {
            uv_configuration::BuildIsolation::Isolate => BuildIsolation::Isolated,
            uv_configuration::BuildIsolation::Shared => {
                environment = PythonEnvironment::from_interpreter(interpreter.clone());
                BuildIsolation::Shared(&environment)
            }
            uv_configuration::BuildIsolation::SharedPackage(packages) => {
                environment = PythonEnvironment::from_interpreter(interpreter.clone());
                BuildIsolation::SharedPackage(&environment, packages)
            }
        };

        let options = OptionsBuilder::new()
            .resolution_mode(*resolution)
            .prerelease(prerelease.clone())
            .fork_strategy(*fork_strategy)
            .exclude_newer(exclude_newer.clone())
            .index_strategy(*index_strategy)
            .build_options(build_options.clone())
            .build();
        let hasher = HashStrategy::collect(HashOutput::Direct);
        let build_hasher = HashStrategy::from_constraints(
            build_constraints,
            Some(&interpreter.to_resolver_marker_environment()),
            *build_hash_checking,
        )?;

        let flat_index = FlatIndex::load(&client, cache, index_locations).await?;

        let extra_build_requires =
            LoweredExtraBuildDependencies::from_non_lowered(extra_build_dependencies.clone())
                .into_inner();
        let build_dispatch = BuildDispatch::new(
            &client,
            cache,
            build_constraints,
            interpreter,
            index_locations,
            &flat_index,
            dependency_metadata,
            state.clone().into_inner(),
            *index_strategy,
            config_setting,
            config_settings_package,
            build_isolation,
            &extra_build_requires,
            extra_build_variables,
            *link_mode,
            build_options,
            &build_hasher,
            exclude_newer.clone(),
            sources.clone(),
            SourceTreeEditablePolicy::Tool,
            workspace_cache.clone(),
            concurrency.clone(),
            preview,
        );
        let database = DistributionDatabase::new(
            &client,
            &build_dispatch,
            concurrency.downloads_semaphore.clone(),
        );

        let requires_python =
            RequiresPython::greater_than_equal_version(&interpreter.python_minor_version());
        let Self { root, lock } = self;
        let validated = ValidatedLock::validate(
            lock,
            &root,
            &BTreeMap::new(),
            &[],
            &BTreeMap::new(),
            requirements,
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            constraints,
            overrides,
            excludes,
            build_constraints,
            &Conflicts::empty(),
            None,
            None,
            dependency_metadata,
            interpreter,
            &requires_python,
            index_locations,
            upgrade,
            Some(refresh),
            &options,
            &hasher,
            state.index(),
            &database,
            preview,
            printer,
        )
        .await?;
        let satisfied = validated.is_satisfied();
        let usable = validated.is_usable();

        Ok(ValidatedToolLock {
            lock: Self {
                root,
                lock: validated.into_lock(),
            },
            satisfied,
            usable,
        })
    }

    /// Project the universal lock into a specific environment.
    pub(super) fn to_resolution(
        &self,
        project_name: Option<&PackageName>,
        interpreter: &Interpreter,
        python_platform: Option<&TargetTriple>,
        build_options: &BuildOptions,
    ) -> anyhow::Result<Resolution> {
        struct ToolLockInstallTarget<'lock> {
            tool_lock: &'lock ToolLock,
            project_name: Option<&'lock PackageName>,
        }

        impl<'lock> Installable<'lock> for ToolLockInstallTarget<'lock> {
            fn install_path(&self) -> &'lock Path {
                &self.tool_lock.root
            }

            fn lock(&self) -> &'lock Lock {
                &self.tool_lock.lock
            }

            fn roots(&self) -> impl Iterator<Item = &PackageName> {
                std::iter::empty()
            }

            fn project_name(&self) -> Option<&PackageName> {
                self.project_name
            }
        }

        let markers = resolution_markers(None, python_platform, interpreter);
        let tags = resolution_tags(None, python_platform, interpreter)?;
        Ok(ToolLockInstallTarget {
            tool_lock: self,
            project_name,
        }
        .to_resolution(
            &markers,
            &tags,
            &ExtrasSpecification::default().with_defaults(DefaultExtras::default()),
            &DependencyGroupsWithDefaults::none(),
            build_options,
            &InstallOptions::default(),
        )?)
    }
}

/// Build an environment specification for a tool, preferring versions from its existing lock when
/// available, then falling back to the installed environment.
pub(super) fn tool_environment_spec<'lock>(
    requirements: RequirementsSpecification,
    lock: Option<&'lock ToolLock>,
    site_packages: Option<&SitePackages>,
) -> EnvironmentSpecification<'lock> {
    let specification = EnvironmentSpecification::from(requirements);
    if let Some(lock) = lock {
        return specification.with_preferences(PreferenceLocation::Lock {
            lock: &lock.lock,
            install_path: &lock.root,
        });
    }

    let preferences = site_packages
        .into_iter()
        .flat_map(|site_packages| site_packages.iter().filter_map(Preference::from_installed))
        .collect::<Vec<_>>();
    if preferences.is_empty() {
        return specification;
    }

    specification.with_preferences(PreferenceLocation::Entries(preferences))
}
/// Given a no-solution error and the [`Interpreter`] that was used during the solve, attempt to
/// discover an alternate [`Interpreter`] that satisfies the `requires-python` constraint.
pub(super) async fn refine_interpreter(
    interpreter: &Interpreter,
    python_request: Option<&PythonRequest>,
    err: &ResolveError,
    client_builder: &BaseClientBuilder<'_>,
    reporter: &PythonDownloadReporter,
    install_mirrors: &PythonInstallMirrors,
    python_preference: PythonPreference,
    python_arch: Option<PythonArchitecture>,
    python_downloads: PythonDownloads,
    cache: &Cache,
) -> Result<Option<Interpreter>, uv_python_discovery::Error> {
    let Some(no_solution_err) = err.as_no_solution() else {
        return Ok(None);
    };

    // Infer the `requires-python` constraint from the error.
    let requires_python = no_solution_err.find_requires_python();

    // If the existing interpreter already satisfies the `requires-python` constraint, we don't need
    // to refine it. We'd expect to fail again anyway.
    if requires_python.contains(interpreter.python_version()) {
        return Ok(None);
    }

    // We want an interpreter that's as close to the required version as possible. If we choose the
    // "latest" Python, we risk choosing a version that lacks wheels for the tool's requirements
    // (assuming those requirements don't publish source distributions).
    //
    // TODO(charlie): Solve for the Python version iteratively (or even, within the resolver
    // itself). The current strategy can also fail if the tool's requirements have greater
    // `requires-python` constraints, and we didn't see them in the initial solve. It can also fail
    // if the tool's requirements don't publish wheels for this interpreter version, though that's
    // rarer.
    let lower_bound = match requires_python.as_ref() {
        Bound::Included(version) => VersionSpecifier::greater_than_equal_version(version.clone()),
        Bound::Excluded(version) => VersionSpecifier::greater_than_version(version.clone()),
        Bound::Unbounded => unreachable!("`requires-python` should never be unbounded"),
    };

    let upper_bound = match requires_python.as_ref() {
        Bound::Included(version) => {
            let major = version.release().first().copied().unwrap_or(0);
            let minor = version.release().get(1).copied().unwrap_or(0);
            VersionSpecifier::less_than_version(Version::new([major, minor + 1]))
        }
        Bound::Excluded(version) => {
            let major = version.release().first().copied().unwrap_or(0);
            let minor = version.release().get(1).copied().unwrap_or(0);
            VersionSpecifier::less_than_version(Version::new([major, minor + 1]))
        }
        Bound::Unbounded => unreachable!("`requires-python` should never be unbounded"),
    };

    let requires_python_request = PythonRequest::Version(VersionRequest::from_specifiers(
        VersionSpecifiers::from_iter([lower_bound, upper_bound]),
        PythonVariant::default(),
    ));

    debug!("Refining interpreter with: {requires_python_request}");

    let interpreter = PythonInstallation::find_or_download(
        Some(&requires_python_request),
        EnvironmentPreference::OnlySystem,
        python_preference,
        python_arch,
        python_downloads,
        client_builder,
        cache,
        Some(reporter),
        install_mirrors.mirrors(),
        install_mirrors.python_downloads_json_url.as_deref(),
    )
    .await?
    .into_interpreter();

    // If the user passed a `--python` request, and the refined interpreter is incompatible, we
    // can't use it.
    if let Some(python_request) = python_request {
        if !interpreter.matches_request(
            &python_request.with_default_arch(python_arch.map(PythonArchitecture::into_inner)),
            cache,
        ) {
            return Ok(None);
        }
    }

    Ok(Some(interpreter))
}

/// A command to expose from an installed distribution.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Executable<'a> {
    package: &'a PackageName,
    name: String,
    source: PathBuf,
    target: PathBuf,
}

/// Dependencies whose executables are exported alongside the root tool.
pub(super) fn executable_dependencies(name: &PackageName, tool: &Tool) -> BTreeSet<PackageName> {
    tool.entrypoints()
        .iter()
        .filter_map(|entry| entry.from.as_deref()?.parse().ok())
        .filter(|package| package != name)
        .collect()
}

/// Collect the commands listed in the installed distribution's `RECORD`.
fn package_executables<'a>(
    site_packages: &SitePackages,
    dist: &'a InstalledDist,
    directory: &Path,
) -> Result<BTreeSet<Executable<'a>>, uv_tool::Error> {
    let package = dist.name();
    let paths = entrypoint_paths(site_packages, package, dist.version())?;
    Ok(paths
        .into_iter()
        .map(|(name, source)| {
            let target = directory.join(source.file_name().unwrap_or_else(|| OsStr::new(&name)));
            Executable {
                package,
                name,
                source,
                target,
            }
        })
        .collect())
}

/// Collect every proposed command before changing the executable directory.
fn tool_executables<'a>(
    site_packages: &'a SitePackages,
    directory: &Path,
    name: &PackageName,
    dependencies: &BTreeSet<PackageName>,
    previous: Option<&Tool>,
    printer: Printer,
) -> anyhow::Result<Vec<Executable<'a>>> {
    let mut commands = Vec::new();
    let mut targets = BTreeMap::new();
    for package in dependencies.iter().chain(std::iter::once(name)) {
        let installed = site_packages.get_packages(package);
        let executables = match installed.first() {
            Some(dist) => package_executables(site_packages, dist, directory)?,
            None if package == name => BTreeSet::new(),
            None => bail!("Expected package `{package}` to be installed"),
        };
        if executables.is_empty() {
            if package == name {
                return Err(NoExecutablesError::Root {
                    package: name.clone(),
                    matching_dependency_packages: matching_packages(name.as_ref(), site_packages)
                        .into_iter()
                        .map(|dist| dist.name().clone())
                        .collect(),
                }
                .into());
            }
            let err = NoExecutablesError::Dependency {
                package: package.clone(),
            };
            // The receipt records `--with-executables-from` on each entrypoint.
            // Dropping the last one would also forget the selection for future upgrades.
            if previous.is_some_and(|tool| executable_dependencies(name, tool).contains(package)) {
                return Err(err.into());
            }
            writeln!(
                printer.stdout(),
                "{}",
                ErrorWithHints::new(&err, err.hints())
            )?;
        }
        for command in executables {
            if let Some(other) = targets.insert(command.target.clone(), package) {
                bail!(
                    "Executable `{}` is provided by both `{other}` and `{package}`",
                    command.name
                );
            }
            commands.push(command);
        }
    }
    Ok(commands)
}

/// Move owned launchers aside first. Checking the remaining directory entries
/// lets the filesystem resolve directory aliases and case-only renames.
fn install_executables(
    commands: Vec<Executable<'_>>,
    owned: BTreeSet<PathBuf>,
    transaction: &mut ToolTransaction,
    force: bool,
    existing: bool,
) -> anyhow::Result<Vec<ToolEntrypoint>> {
    for path in owned {
        transaction.displace(&path)?;
    }

    let mut conflicts = BTreeSet::new();
    for command in &commands {
        if force {
            transaction.displace(&command.target)?;
        } else {
            match fs_err::symlink_metadata(&command.target) {
                Ok(_) => {
                    conflicts.insert(&command.name);
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
    }
    if !conflicts.is_empty() {
        let (plural, verb) = if conflicts.len() == 1 {
            ("", "exists")
        } else {
            ("s", "exist")
        };
        let overwrite = if existing {
            "uv tool install --force"
        } else {
            "--force"
        };
        bail!(
            "Executable{plural} already {verb}: {} (use `{overwrite}` to overwrite)",
            conflicts.iter().map(|name| name.bold()).join(", ")
        );
    }

    let mut entries = Vec::with_capacity(commands.len());
    for command in commands {
        debug!("Installing executable: {}", command.name);
        transaction
            .publish(&command.source, &command.target)
            .with_context(|| format!("Failed to install executable `{}`", command.name))?;
        entries.push(ToolEntrypoint::new(
            &command.name,
            command.target,
            command.package.to_string(),
        ));
    }
    Ok(entries)
}

/// Publish the launchers and metadata together with the environment.
pub(super) fn finalize_tool_install(
    mut transaction: ToolTransaction,
    environment: &PythonEnvironment,
    name: &PackageName,
    dependencies: &BTreeSet<PackageName>,
    installed_tools: &InstalledTools,
    previous: Option<&Tool>,
    tool: Tool,
    force: bool,
    lock: Option<&ToolLock>,
    printer: Printer,
) -> anyhow::Result<InstalledExecutables> {
    let directory = uv_tool::tool_executable_dir()?;
    fs_err::create_dir_all(&directory).context("Failed to create executable directory")?;
    let site_packages = SitePackages::from_environment(environment)?;
    let backup = transaction.previous_environment();
    let commands = tool_executables(
        &site_packages,
        &directory,
        name,
        dependencies,
        previous,
        printer,
    )?;

    let candidates: Vec<_> = if let Some(previous) = previous {
        previous
            .entrypoints()
            .iter()
            .map(|entry| entry.install_path.clone())
            .collect()
    } else if backup.is_some() {
        // A missing or invalid receipt cannot authorize overwrites. Check the
        // new destinations against the old environment to recover its launchers.
        commands
            .iter()
            .map(|command| command.target.clone())
            .collect()
    } else {
        Vec::new()
    };
    let owned = owned_launchers(installed_tools, name, backup.as_deref(), candidates, None)?;
    let entries =
        install_executables(commands, owned, &mut transaction, force, previous.is_some())?;

    commit_tool(
        transaction,
        installed_tools,
        name,
        tool.with_entrypoints(entries.clone()),
        lock,
    )?;
    Ok(InstalledExecutables { directory, entries })
}

/// The lock and receipt must describe the same installation.
pub(super) fn commit_tool(
    mut transaction: ToolTransaction,
    installed_tools: &InstalledTools,
    name: &PackageName,
    tool: Tool,
    lock: Option<&ToolLock>,
) -> anyhow::Result<()> {
    let directory = installed_tools.tool_dir(name);
    transaction.save_metadata(&directory)?;
    ToolLock::write(&directory, lock)?;
    installed_tools.add_tool_receipt(name, tool)?;
    transaction.commit();
    Ok(())
}

/// Confirm the installation only once the tool and its launchers are committed.
pub(super) struct InstalledExecutables {
    directory: PathBuf,
    entries: Vec<ToolEntrypoint>,
}

impl InstalledExecutables {
    pub(super) fn report(&self, name: &PackageName, printer: Printer) -> anyhow::Result<()> {
        for entries in self.entries.chunk_by(|left, right| left.from == right.from) {
            let names = entries
                .iter()
                .map(|entry| &entry.name)
                .collect::<BTreeSet<_>>();
            let plural = if names.len() == 1 { "" } else { "s" };
            let provider = match entries[0].from.as_deref() {
                Some(package) if package != name.as_ref() => format!(" from `{package}`"),
                _ => String::new(),
            };
            writeln!(
                printer.stderr(),
                "Installed {} executable{plural}{provider}: {}",
                names.len(),
                names.iter().map(|name| name.bold()).join(", ")
            )?;
        }
        warn_out_of_path(&self.directory);
        Ok(())
    }
}

fn warn_out_of_path(executable_directory: &Path) {
    // If the executable directory isn't on the user's PATH, warn.
    if !Shell::contains_path(executable_directory) {
        if let Some(shell) = Shell::from_env() {
            if let Some(command) = shell.prepend_path(executable_directory) {
                if shell.supports_update() {
                    warn_user_once!(
                        "`{}` is not on your PATH. To use installed tools, run `{}` or `{}`.",
                        executable_directory.simplified_display().cyan(),
                        command.green(),
                        "uv tool update-shell".green()
                    );
                } else {
                    warn_user_once!(
                        "`{}` is not on your PATH. To use installed tools, run `{}`.",
                        executable_directory.simplified_display().cyan(),
                        command.green()
                    );
                }
            } else {
                warn_user_once!(
                    "`{}` is not on your PATH. To use installed tools, add the directory to your PATH.",
                    executable_directory.simplified_display().cyan(),
                );
            }
        } else {
            warn_user_once!(
                "`{}` is not on your PATH. To use installed tools, add the directory to your PATH.",
                executable_directory.simplified_display().cyan(),
            );
        }
    }
}
