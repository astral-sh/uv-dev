use uv_configuration::{
    BuildIsolation, BuildOptions, PackageNameSpecifier, PackageSelector, Reinstall, Upgrade,
};
use uv_distribution_types::{Index, Requirement};
use uv_macros::CombineOptions;

use crate::{Combine, PipOptions, ResolverInstallerSchema, if_both};

/// Build restrictions as written in the pip interface. An absent list means
/// the command has no corresponding flag and skips its environment default.
pub struct PipBuildDirectives {
    pub no_binary: Option<Vec<PackageNameSpecifier>>,
    pub no_build: Option<bool>,
    pub only_binary: Option<Vec<PackageNameSpecifier>>,
}

/// Pip options ready to combine across the command line and configuration.
///
/// A whole request such as `--no-upgrade` can cancel package selections in a
/// lower-priority source. Normalize the global flag and its package list
/// together while the source boundary is still available.
#[derive(CombineOptions)]
pub struct PipOptionLayer {
    #[combine(if_both(BuildIsolation::combine))]
    pub build_isolation: Option<BuildIsolation>,
    #[combine(if_both(Upgrade::combine))]
    pub upgrade: Option<Upgrade>,
    #[combine(if_both(Reinstall::combine))]
    pub reinstall: Option<Reinstall>,
    /// Remaining fields use the same policies for file and CLI inputs.
    #[combine(Combine::combine)]
    pub options: PipOptions,
}

impl PipOptionLayer {
    pub fn inherit_shared_indexes(&mut self, indexes: Option<Vec<Index>>) {
        self.options.index =
            ResolverInstallerSchema::merge_index(self.options.index.take(), indexes);
    }

    fn split(mut options: PipOptions) -> (Self, PipBuildDirectives) {
        let directives = PipBuildDirectives {
            no_binary: options.no_binary.take(),
            no_build: options.no_build.take(),
            only_binary: options.only_binary.take(),
        };
        let layer = Self {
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
        };
        (layer, directives)
    }

    /// Place every CLI index, including legacy URL options, ahead of file indexes.
    pub fn command_line(mut args: PipOptions) -> (Self, PipBuildDirectives) {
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
        Self::split(args)
    }

    /// File discovery combines each namespace separately. For a given key,
    /// even the user's pip setting takes precedence over the project's shared setting.
    ///
    /// Combine file keys before interpreting package selections. For example,
    /// `pip.upgrade = false` still upgrades packages listed in the shared
    /// `upgrade-package`. On the CLI, `--no-upgrade` cancels that selection.
    ///
    /// Top-level build restrictions use booleans and package lists. Resolve
    /// them separately from pip's ordered specifiers and reset directives.
    pub fn configured(pip: PipOptions, shared: ResolverInstallerSchema) -> (Self, BuildOptions) {
        let ResolverInstallerSchema {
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
            no_build,
            no_build_package,
            no_binary,
            no_binary_package,
            torch_backend,
        } = shared;
        let shared = PipOptions {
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
        };
        let (layer, directives) = Self::split(pip.combine(shared));
        let no_binary =
            PackageSelector::from_pip_args(directives.no_binary.unwrap_or_default(), false)
                .combine(PackageSelector::from_args(
                    no_binary,
                    no_binary_package.unwrap_or_default(),
                ));
        let no_build = PackageSelector::from_pip_args(
            directives.only_binary.unwrap_or_default(),
            directives.no_build.unwrap_or_default(),
        )
        .combine(PackageSelector::from_args(
            no_build,
            no_build_package.unwrap_or_default(),
        ));

        (
            layer,
            BuildOptions {
                no_binary,
                no_build,
            },
        )
    }
}
