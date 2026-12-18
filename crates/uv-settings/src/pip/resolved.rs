use std::path::PathBuf;

use anyhow::{Result, ensure};

use uv_configuration::{
    AnnotationStyle, BreakSystemPackagesRequest, BuildIsolation, CompileBytecodeRequest,
    DependencyMode, ExcludeNewer, ExtrasSpecification, ForkStrategy, HashCheckingMode,
    IndexStrategy, KeyringProviderType, NoSources, Prerelease, Reinstall, ResolutionMode,
    TargetTriple, Upgrade,
};
use uv_distribution_types::{
    ConfigSettings, DependencyMetadata, ExtraBuildVariables, PackageConfigSettings,
    SupportedVariantProperties,
};
use uv_install_wheel::LinkMode;
use uv_normalize::{PackageName, PipGroupName};
use uv_pep440::Version;
use uv_python_types::{Prefix, PythonVersion, SystemPythonRequest, Target};
use uv_torch::{AmdGpuArchitecture, TorchMode};
use uv_workspace::pyproject::ExtraBuildDependencies;

use super::{PipConfiguration, PipOptionLayer};
use crate::{
    Combine, EnvironmentOptions, IndexOptions, PipBuildEnvironment, PipBuildInputs,
    PipIndexOptions, PipOptions, PythonInstallMirrors, resolve_prerelease,
};

/// The resolved settings to use for an invocation of the `pip` CLI.
///
/// Represents the shared settings that are used across all `pip` commands. Analogous to the
/// settings contained in the `[tool.uv.pip]` table.
#[derive(Debug, Clone)]
pub struct PipSettings {
    pub index_options: PipIndexOptions,
    pub python: Option<String>,
    pub install_mirrors: PythonInstallMirrors,
    pub system: SystemPythonRequest,
    pub extras: ExtrasSpecification,
    pub groups: Vec<PipGroupName>,
    pub break_system_packages: BreakSystemPackagesRequest,
    pub target: Option<Target>,
    pub prefix: Option<Prefix>,
    pub index_strategy: IndexStrategy,
    pub keyring_provider: KeyringProviderType,
    pub torch_backend: Option<TorchMode>,
    pub cuda_driver_version: Option<Version>,
    pub amd_gpu_architecture: Option<AmdGpuArchitecture>,
    pub build_isolation: BuildIsolation,
    pub extra_build_dependencies: ExtraBuildDependencies,
    pub extra_build_variables: ExtraBuildVariables,
    pub build_options: PipBuildInputs,
    pub allow_empty_requirements: bool,
    pub strict: bool,
    pub dependency_mode: DependencyMode,
    pub resolution: ResolutionMode,
    pub prerelease: Prerelease,
    pub fork_strategy: ForkStrategy,
    pub variants_target: Option<SupportedVariantProperties>,
    pub dependency_metadata: DependencyMetadata,
    pub output_file: Option<PathBuf>,
    pub no_strip_extras: bool,
    pub no_strip_markers: bool,
    pub no_annotate: bool,
    pub no_header: bool,
    pub custom_compile_command: Option<String>,
    pub generate_hashes: bool,
    pub config_setting: ConfigSettings,
    pub config_settings_package: PackageConfigSettings,
    pub python_version: Option<PythonVersion>,
    pub python_platform: Option<TargetTriple>,
    pub universal: bool,
    pub exclude_newer: ExcludeNewer,
    pub no_emit_package: Vec<PackageName>,
    pub emit_index_url: bool,
    pub emit_find_links: bool,
    pub emit_build_options: bool,
    pub emit_marker_expression: bool,
    pub emit_index_annotation: bool,
    pub annotation_style: AnnotationStyle,
    pub link_mode: Option<LinkMode>,
    pub compile_bytecode: CompileBytecodeRequest,
    pub sources: NoSources,
    pub hash_checking: Option<HashCheckingMode>,
    pub upgrade: Upgrade,
    pub reinstall: Reinstall,
}

impl PipConfiguration {
    /// Apply the invocation over these file defaults, including any explicit build restrictions.
    ///
    /// Build commands must pass the invocation's `require_build_hashes` flag
    /// to [`Self::build_hash_checking`] before validating interpreter arguments
    /// so the preview warning is emitted even if those arguments are invalid.
    /// This method returns an error if the flag is supplied in `args`.
    pub fn resolve(
        self,
        mut args: PipOptions,
        build_environment: PipBuildEnvironment,
        environment: EnvironmentOptions,
    ) -> Result<PipSettings> {
        ensure!(
            args.require_build_hashes.is_none(),
            "Pass `require_build_hashes` to `PipConfiguration::build_hash_checking` before calling `resolve`"
        );
        let Self {
            mut layer,
            configured_bans,
            shared_indexes,
            install_mirrors: filesystem_install_mirrors,
        } = self;
        // Name lookup uses only shared index declarations. Add them to the
        // configured pip indexes once the CLI names have been resolved.
        layer.options.index = PipOptions::merge_index(layer.options.index.take(), shared_indexes);
        args.no_sources_package = environment.no_sources_package(args.no_sources_package);
        let (command_line, directives) = PipOptionLayer::command_line(args);
        let PipOptionLayer {
            options,
            build_isolation,
            upgrade,
            reinstall,
        } = command_line.combine(layer);
        let PipOptions {
            python,
            system,
            break_system_packages,
            target,
            prefix,
            index,
            proxy_index,
            index_url,
            extra_index_url,
            no_index,
            find_links,
            index_strategy,
            torch_backend,
            keyring_provider,
            // The configured value participates in the earlier build_hash_checking step.
            require_build_hashes: _,
            extra_build_dependencies,
            extra_build_variables,
            strict,
            extra,
            all_extras,
            no_extra,
            group,
            no_deps,
            allow_empty_requirements,
            resolution,
            prerelease,
            prerelease_package,
            fork_strategy,
            dependency_metadata,
            output_file,
            no_strip_extras,
            no_strip_markers,
            no_annotate,
            no_header,
            custom_compile_command,
            generate_hashes,
            config_settings,
            config_settings_package,
            python_version,
            python_platform,
            universal,
            exclude_newer,
            no_emit_package,
            emit_index_url,
            emit_find_links,
            emit_build_options,
            emit_marker_expression,
            emit_index_annotation,
            annotation_style,
            link_mode,
            compile_bytecode,
            require_hashes,
            verify_hashes,
            no_sources,
            no_sources_package,
            exclude_newer_package,
            // Build restrictions were taken from each source before combining ordinary keys.
            no_binary: _,
            no_build: _,
            only_binary: _,
            // Normalized by PipOptionLayer before merging the invocation.
            no_build_isolation: _,
            no_build_isolation_package: _,
            reinstall: _,
            reinstall_package: _,
            upgrade: _,
            upgrade_package: _,
        } = options;
        let indexes = IndexOptions {
            index,
            proxy_index,
            index_url,
            extra_index_url,
            no_index,
            find_links,
        };

        Ok(PipSettings {
            index_options: environment.pip_indexes(indexes)?,
            extras: ExtrasSpecification::from_args(
                extra.unwrap_or_default(),
                no_extra.unwrap_or_default(),
                // TODO(blueraft): support no_default_extras
                false,
                // TODO(blueraft): support only_extra
                vec![],
                all_extras.unwrap_or_default(),
            ),

            groups: group.unwrap_or_default(),
            dependency_mode: if no_deps.unwrap_or_default() {
                DependencyMode::Direct
            } else {
                DependencyMode::Transitive
            },
            resolution: resolution.unwrap_or_default(),
            prerelease: resolve_prerelease(
                prerelease.unwrap_or_default(),
                prerelease_package.unwrap_or_default(),
            ),
            fork_strategy: fork_strategy.unwrap_or_default(),
            variants_target: environment.variants_target,
            dependency_metadata: DependencyMetadata::from_entries(
                dependency_metadata.unwrap_or_default(),
            ),
            output_file,
            no_strip_extras: no_strip_extras.unwrap_or_default(),
            no_strip_markers: no_strip_markers.unwrap_or_default(),
            no_annotate: no_annotate.unwrap_or_default(),
            no_header: no_header.unwrap_or_default(),
            custom_compile_command,
            annotation_style: annotation_style.unwrap_or_default(),
            index_strategy: index_strategy.unwrap_or_default(),
            keyring_provider: keyring_provider.unwrap_or_default(),
            generate_hashes: generate_hashes.unwrap_or_default(),
            allow_empty_requirements: allow_empty_requirements.unwrap_or_default(),
            build_isolation: build_isolation.unwrap_or_default(),
            extra_build_dependencies: extra_build_dependencies.unwrap_or_default(),
            extra_build_variables: extra_build_variables.unwrap_or_default(),
            config_setting: config_settings.unwrap_or_default(),
            config_settings_package: config_settings_package.unwrap_or_default(),
            torch_backend,
            cuda_driver_version: environment.cuda_driver_version.clone(),
            amd_gpu_architecture: environment.amd_gpu_architecture,
            python_version,
            python_platform,
            universal: universal.unwrap_or_default(),
            exclude_newer: ExcludeNewer::from_args(
                exclude_newer,
                exclude_newer_package
                    .unwrap_or_default()
                    .into_iter()
                    .map(Into::into)
                    .collect(),
            ),
            no_emit_package: no_emit_package.unwrap_or_default(),
            emit_index_url: emit_index_url.unwrap_or_default(),
            emit_find_links: emit_find_links.unwrap_or_default(),
            emit_build_options: emit_build_options.unwrap_or_default(),
            emit_marker_expression: emit_marker_expression.unwrap_or_default(),
            emit_index_annotation: emit_index_annotation.unwrap_or_default(),
            link_mode,
            hash_checking: HashCheckingMode::from_args(require_hashes, verify_hashes),
            python,
            system: system.unwrap_or_default(),
            break_system_packages: break_system_packages.unwrap_or_default(),
            target: target.map(Target::from),
            prefix: prefix.map(Prefix::from),
            compile_bytecode: compile_bytecode.unwrap_or_default(),
            sources: NoSources::from_args(no_sources, no_sources_package.unwrap_or_default()),
            strict: strict.unwrap_or_default(),
            upgrade: upgrade.unwrap_or_default(),
            reinstall: reinstall.unwrap_or_default(),
            build_options: configured_bans.select(
                directives,
                build_environment,
                *environment.build,
            )?,
            install_mirrors: environment
                .install_mirrors
                .combine(filesystem_install_mirrors),
        })
    }
}
