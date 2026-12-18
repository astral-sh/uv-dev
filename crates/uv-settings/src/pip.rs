mod build;

use uv_configuration::{BuildIsolation, HashCheckingMode, Reinstall, Upgrade};
use uv_distribution_types::{Index, Requirement};
use uv_macros::CombineOptions;

use crate::{
    Combine, EnvironmentOptions, FilesystemOptions, PipOptions, PythonInstallMirrors,
    ResolverInstallerOptions, ResolverInstallerSchema, resolve_build_hash_checking,
};
pub use build::{
    CliFormatBan, ConfiguredBans, PipBuildDirectives, PipBuildInputs, PipBuildResolution,
};

/// Configured pip settings after applying the pip namespace over shared keys.
pub struct PipConfiguration {
    pub layer: PipOptionLayer,
    pub configured_bans: ConfiguredBans,
    pub install_mirrors: PythonInstallMirrors,
    // CLI index names are looked up in the shared namespace only.
    pub shared_indexes: Option<Vec<Index>>,
}

impl PipConfiguration {
    pub fn new(filesystem: Option<FilesystemOptions>) -> Self {
        let crate::Options {
            mut top_level,
            pip,
            install_mirrors,
            ..
        } = filesystem
            .map(FilesystemOptions::into_options)
            .unwrap_or_default();
        let mut pip = pip.unwrap_or_default();
        let configured_bans = ConfiguredBans::take(&mut pip, &mut top_level);
        let shared_indexes = top_level.index.take();
        let layer = PipOptionLayer::configured(pip, top_level);
        Self {
            layer,
            configured_bans,
            install_mirrors,
            shared_indexes,
        }
    }

    pub fn shared_indexes(&self) -> &[Index] {
        self.shared_indexes.as_deref().unwrap_or_default()
    }

    /// Build commands emit the preview warning before resolving interpreter arguments.
    pub fn build_hash_checking(
        &self,
        cli: Option<bool>,
        environment: &EnvironmentOptions,
    ) -> HashCheckingMode {
        let invocation =
            PipOptions::merge_require_build_hashes(cli, environment.require_build_hashes);
        let required = PipOptions::merge_require_build_hashes(
            invocation,
            self.layer.options.require_build_hashes,
        );
        resolve_build_hash_checking(required)
    }
}

/// Pip options ready to combine across the command line and configuration.
///
/// A whole request such as `--no-upgrade` can cancel package selections in a
/// lower-priority source. Normalize the global flag and its package list
/// together while the source boundary is still available.
#[derive(CombineOptions)]
pub struct PipOptionLayer {
    #[combine(policy_from = ResolverInstallerOptions)]
    pub build_isolation: Option<BuildIsolation>,
    #[combine(policy_from = ResolverInstallerOptions)]
    pub upgrade: Option<Upgrade>,
    #[combine(policy_from = ResolverInstallerOptions)]
    pub reinstall: Option<Reinstall>,
    /// Remaining fields use the same policies for file and CLI inputs.
    #[combine(Combine::combine)]
    pub options: PipOptions,
}

impl PipOptionLayer {
    /// Name lookup uses only shared index declarations. Add them to the
    /// configured pip indexes once the CLI names have been resolved.
    pub fn inherit_shared_indexes(&mut self, indexes: Option<Vec<Index>>) {
        self.options.index = PipOptions::merge_index(self.options.index.take(), indexes);
    }

    fn normalize(mut options: PipOptions) -> Self {
        Self {
            build_isolation: BuildIsolation::from_args(
                options.no_build_isolation.take(),
                options
                    .no_build_isolation_package
                    .take()
                    .unwrap_or_default(),
            ),
            upgrade: Upgrade::from_args(
                options.upgrade.take(),
                options
                    .upgrade_package
                    .take()
                    .into_iter()
                    .flatten()
                    .map(Requirement::from)
                    .collect(),
                Vec::new(),
            ),
            reinstall: Reinstall::from_args(
                options.reinstall.take(),
                options.reinstall_package.take().unwrap_or_default(),
            ),
            options,
        }
    }

    /// Place every CLI index, including legacy URL options, ahead of file indexes.
    pub fn command_line(mut args: PipOptions) -> Self {
        if args.extra_index_url.is_some() || args.index_url.is_some() {
            let indexes = args.index.get_or_insert_default();
            indexes.extend(
                args.extra_index_url
                    .take()
                    .into_iter()
                    .flatten()
                    .map(Index::from),
            );
            indexes.extend(args.index_url.take().map(Index::from));
        }
        Self::normalize(args)
    }

    /// For ordinary keys, file discovery combines each namespace separately. For a given key,
    /// even the user's pip setting takes precedence over the project's shared setting.
    ///
    /// Combine file keys before interpreting package selections. For example,
    /// `pip.upgrade = false` still upgrades packages listed in the shared
    /// `upgrade-package`. On the CLI, `--no-upgrade` cancels that selection.
    fn configured(pip: PipOptions, shared: ResolverInstallerSchema) -> Self {
        let keys = pip.combine(shared.into_pip_defaults());
        Self::normalize(keys)
    }
}

impl ResolverInstallerSchema {
    /// Map shared keys to pip keys. Build restrictions accumulate across namespaces in [`ConfiguredBans`].
    fn into_pip_defaults(self) -> PipOptions {
        let Self {
            index,
            proxy_index,
            index_url,
            extra_index_url,
            no_index,
            find_links,
            index_strategy,
            keyring_provider,
            resolution,
            prerelease,
            prerelease_package,
            fork_strategy,
            dependency_metadata,
            config_settings,
            config_settings_package,
            no_build_isolation,
            require_build_hashes,
            no_build_isolation_package,
            extra_build_dependencies,
            extra_build_variables,
            exclude_newer,
            exclude_newer_package,
            link_mode,
            compile_bytecode,
            no_sources,
            no_sources_package,
            upgrade,
            upgrade_package,
            reinstall,
            reinstall_package,
            no_build: _,
            no_build_package: _,
            no_binary: _,
            no_binary_package: _,
            torch_backend,
        } = self;
        PipOptions {
            index,
            proxy_index,
            index_url,
            extra_index_url,
            no_index,
            find_links,
            index_strategy,
            keyring_provider,
            no_build_isolation,
            require_build_hashes,
            no_build_isolation_package,
            extra_build_dependencies,
            extra_build_variables,
            resolution,
            prerelease,
            prerelease_package,
            fork_strategy,
            dependency_metadata,
            config_settings,
            config_settings_package,
            exclude_newer,
            exclude_newer_package,
            link_mode,
            compile_bytecode,
            no_sources,
            no_sources_package,
            upgrade,
            upgrade_package,
            reinstall,
            reinstall_package,
            torch_backend,
            ..PipOptions::default()
        }
    }
}
