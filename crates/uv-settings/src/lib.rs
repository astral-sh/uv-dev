use std::ffi::{OsStr, OsString};
use std::fmt;
use std::iter;
use std::num::NonZeroUsize;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use clap::ValueEnum;
use serde::{Deserialize, Deserializer};
use serde_ignored::Path as IgnoredPath;
use toml_writer::{TomlKeyBuilder, TomlWrite};
use tracing::info_span;
use uv_client::{DEFAULT_CONNECT_TIMEOUT, DEFAULT_READ_TIMEOUT, DEFAULT_READ_TIMEOUT_UPLOAD};
use uv_configuration::{
    ForkStrategy, GitLfsSetting, IndexStrategy, KeyringProviderType, PrereleaseMode,
    ProjectBuildBackend, RequiredVersion, RequirementsInput, ResolutionMode,
};
use uv_dirs::{system_config_file, user_config_dir};
use uv_distribution_types::{
    ExcludeNewerOverride, IndexUrlError, Origin, SupportedVariantProperties,
};
use uv_flags::EnvironmentFlags;
use uv_fs::Simplified;
use uv_install_wheel::LinkMode;
use uv_normalize::{GroupName, PackageName};
use uv_pep440::Version;
use uv_python_types::{PythonArchitecture, PythonDownloads};
use uv_redacted::SafeUrl;
use uv_static::{
    EnvVars, InvalidEnvironmentVariable, parse_boolish, parse_boolish_environment_variable,
    parse_environment_path, parse_environment_value,
};
use uv_torch::{AmdGpuArchitecture, TorchMode};
use uv_warnings::warn_user;

pub use crate::combine::*;
pub use crate::index_environment::{IndexSettingsError, PipIndexOptions};
pub use crate::resolved::*;
pub use crate::settings::*;

mod combine;
mod index_environment;
mod resolved;
mod settings;

/// Settings and unrecognized option names from a single configuration file.
#[derive(Debug, Clone)]
struct ParsedOptions {
    options: Options,
    unknown: Vec<UnknownSetting>,
}

/// An unrecognized key and its enclosing settings table, if any.
#[derive(Debug, Clone)]
struct UnknownSetting {
    group: Option<&'static str>,
    key: String,
}

impl UnknownSetting {
    /// Render the key as a TOML path under the given prefix.
    fn display(&self, prefix: &[&str]) -> impl fmt::Display {
        fmt::from_fn(move |formatter| {
            let mut writer = DiagnosticKeyWriter(formatter);
            let components = prefix
                .iter()
                .copied()
                .chain(self.group)
                .chain(iter::once(self.key.as_str()));
            for (index, component) in components.enumerate() {
                if index > 0 {
                    writer.key_sep()?;
                }
                let key = TomlKeyBuilder::new(component);
                writer.key(key.as_unquoted().unwrap_or_else(|| key.as_basic()))?;
            }
            Ok(())
        })
    }
}

/// Escape nonprinting Unicode that the TOML writer can include verbatim.
///
/// Quoted keys must use basic strings so TOML interprets the emitted `\u` and `\U`
/// sequences as Unicode escapes. Literal strings preserve them as text.
struct DiagnosticKeyWriter<W>(W);

impl<W: fmt::Write> fmt::Write for DiagnosticKeyWriter<W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for character in text.chars() {
            if !character.is_ascii() && character.escape_debug().next() != Some(character) {
                let codepoint = u32::from(character);
                if codepoint <= 0xFFFF {
                    write!(self.0, "\\u{codepoint:04X}")?;
                } else {
                    write!(self.0, "\\U{codepoint:08X}")?;
                }
            } else {
                self.0.write_char(character)?;
            }
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for ParsedOptions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut unknown = Vec::new();
        let options = serde_ignored::deserialize(deserializer, |path| {
            // We only want to collect unknown settings, but `serde_ignored` also reports
            // settings we recognize and parse elsewhere. For example, if `[tool.uv]`
            // contains `unknown` and `sources`, we get these paths.
            //
            //     Root → Map("unknown")
            //     Root → Map("sources") → Some
            //
            // Serde skips `unknown` at the map key. We parse `sources` in `uv-workspace`,
            // so `OptionsWire` declares it as `Option<IgnoredAny>` and Serde skips the
            // value inside `Some`. Matching on `Map` lets us pick out just `unknown`.
            let IgnoredPath::Map { parent, key } = path else {
                return;
            };
            if let IgnoredPath::Root = parent {
                unknown.push(UnknownSetting { group: None, key });
            } else if let IgnoredPath::Some { parent } = parent
                && let IgnoredPath::Map {
                    parent: IgnoredPath::Root,
                    key: group,
                } = parent
            {
                let group = match group.as_str() {
                    "pip" => "pip",
                    "audit" => "audit",
                    _ => return,
                };
                unknown.push(UnknownSetting {
                    group: Some(group),
                    key,
                });
            }
        })?;
        Ok(Self { options, unknown })
    }
}

impl ParsedOptions {
    fn warn_unknown(&self, path: &Path, prefix: &[&str]) {
        for key in &self.unknown {
            warn_user!(
                "Ignoring unknown setting `{}` in `{}`",
                key.display(prefix),
                path.user_display().cyan()
            );
        }
    }
}

/// The [`Options`] as loaded from a configuration file on disk.
#[derive(Debug, Clone)]
pub struct FilesystemOptions(Options);

impl FilesystemOptions {
    /// Convert the [`FilesystemOptions`] into [`Options`].
    pub fn into_options(self) -> Options {
        self.0
    }

    /// Resolve the [`FilesystemOptions`] relative to the given root directory.
    pub fn relative_to(self, root_dir: &Path) -> Result<Self, IndexUrlError> {
        Ok(Self(self.0.relative_to(root_dir)?))
    }
}

impl Deref for FilesystemOptions {
    type Target = Options;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FilesystemOptions {
    /// Load the user [`FilesystemOptions`].
    pub fn user() -> Result<Option<Self>, Error> {
        let Some(dir) = user_config_dir() else {
            return Ok(None);
        };
        let root = dir.join("uv");
        let file = root.join("uv.toml");

        tracing::debug!("Searching for user configuration in: {}", file.display());
        match read_file(&file) {
            Ok(parsed) => {
                tracing::debug!("Found user configuration in: {}", file.display());
                let options = validate_uv_toml(&file, parsed)?;
                Ok(Some(Self(options.with_origin(Origin::User))))
            }
            Err(Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                        | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    pub fn system() -> Result<Option<Self>, Error> {
        if parse_boolish_environment_variable(EnvVars::UV_NO_SYSTEM_CONFIG)? == Some(true) {
            return Ok(None);
        }

        let Some(file) = system_config_file() else {
            return Ok(None);
        };

        tracing::debug!("Found system configuration in: {}", file.display());
        let options = validate_uv_toml(&file, read_file(&file)?)?;
        Ok(Some(Self(options.with_origin(Origin::System))))
    }

    /// Find the [`FilesystemOptions`] for the given path.
    ///
    /// The search starts at the given path and goes up the directory tree until a `uv.toml` file or
    /// `pyproject.toml` file is found.
    pub fn find(path: &Path) -> Result<Option<Self>, Error> {
        for ancestor in path.ancestors() {
            match Self::from_directory(ancestor) {
                Ok(Some(options)) => {
                    return Ok(Some(options));
                }
                Ok(None) => {
                    // Continue traversing the directory tree.
                }
                Err(Error::PyprojectToml(path, err)) => {
                    // If we see an invalid `pyproject.toml`, warn but continue.
                    warn_user!(
                        "Failed to parse `{}` during settings discovery:\n{}",
                        path.user_display().cyan(),
                        textwrap::indent(&err.to_string(), "  ")
                    );
                }
                Err(err) => {
                    // Otherwise, warn and stop.
                    return Err(err);
                }
            }
        }
        Ok(None)
    }

    /// Load a [`FilesystemOptions`] from a directory, preferring a `uv.toml` file over a
    /// `pyproject.toml` file.
    fn from_directory(dir: &Path) -> Result<Option<Self>, Error> {
        // Read a `uv.toml` file in the current directory.
        let path = dir.join("uv.toml");
        match read_file(&path) {
            Ok(parsed) => {
                // If the directory also contains a `[tool.uv]` table in a `pyproject.toml` file,
                // warn.
                let pyproject = dir.join("pyproject.toml");
                if let Ok(content) = fs_err::read_to_string(&pyproject) {
                    let result = info_span!("toml::from_str filesystem options pyproject.toml", path = %pyproject.display())
                        .in_scope(|| toml::from_str::<PyProjectToml>(&content)).ok();
                    if let Some(masked) =
                        result.and_then(|pyproject| pyproject.tool.and_then(|tool| tool.uv))
                    {
                        warn_uv_toml_masked_fields(&masked.options);
                    }
                }

                tracing::debug!("Found workspace configuration at `{}`", path.display());
                let options = validate_uv_toml(&path, parsed)?;
                return Ok(Some(Self(options.with_origin(Origin::Project))));
            }
            Err(Error::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }

        // Read a `pyproject.toml` file in the current directory.
        let path = dir.join("pyproject.toml");
        match fs_err::read_to_string(&path) {
            Ok(content) => {
                // Parse, but skip any `pyproject.toml` that doesn't have a `[tool.uv]` section.
                let pyproject =
                    info_span!("toml::from_str filesystem options pyproject.toml", path = %path.display())
                        .in_scope(|| toml::from_str::<PyProjectToml>(&content))
                        .map_err(|err| {
                            check_pyproject_required_version(&path, &content, err)
                        })?;
                let Some(tool) = pyproject.tool else {
                    tracing::debug!(
                        "Skipping `pyproject.toml` in `{}` (no `[tool]` section)",
                        dir.display()
                    );
                    return Ok(None);
                };
                let Some(parsed) = tool.uv else {
                    tracing::debug!(
                        "Skipping `pyproject.toml` in `{}` (no `[tool.uv]` section)",
                        dir.display()
                    );
                    return Ok(None);
                };

                // A version mismatch takes precedence over warnings about newer settings.
                if !parsed.unknown.is_empty()
                    && let Some(err) =
                        required_version_mismatch(parsed.options.globals.required_version.clone())
                {
                    return Err(err);
                }
                parsed.warn_unknown(&path, &["tool", "uv"]);
                let options = parsed.options.relative_to(&std::path::absolute(dir)?)?;

                tracing::debug!("Found workspace configuration at `{}`", path.display());
                return Ok(Some(Self(options)));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }

        Ok(None)
    }

    /// Load a [`FilesystemOptions`] from a `uv.toml` file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        tracing::debug!("Reading user configuration from: {}", path.display());

        let options = validate_uv_toml(path, read_file(path)?)?;
        Ok(Self(options))
    }
}

impl From<Options> for FilesystemOptions {
    fn from(options: Options) -> Self {
        Self(options)
    }
}

/// Parse a `uv.toml` file and resolve paths relative to its directory.
fn read_file(path: &Path) -> Result<ParsedOptions, Error> {
    let content = fs_err::read_to_string(path)?;
    let mut parsed =
        info_span!("toml::from_str filesystem options uv.toml", path = %path.display())
            .in_scope(|| toml::from_str::<ParsedOptions>(&content))
            .map_err(|err| {
                check_uv_toml_required_version(
                    path,
                    &content,
                    Error::UvToml(path.to_path_buf(), Box::new(err)),
                )
            })?;
    if let Some(parent) = std::path::absolute(path)?.parent() {
        parsed.options = parsed.options.relative_to(parent)?;
    }
    Ok(parsed)
}

/// If `required_version` is set and incompatible with the running uv, return the corresponding
/// [`Error::RequiredVersion`].
fn required_version_mismatch(required_version: Option<RequiredVersion>) -> Option<Error> {
    let required_version = required_version?;
    let package_version = Version::from_str(uv_version::version())
        .expect("uv crate version to be a valid PEP 440 version");
    if required_version.contains(&package_version) {
        None
    } else {
        Some(Error::RequiredVersion {
            required_version,
            package_version,
        })
    }
}

/// On a `pyproject.toml` settings parse error, check whether `tool.uv.required-version` should
/// take precedence over that error.
fn check_pyproject_required_version(path: &Path, content: &str, source: toml::de::Error) -> Error {
    let fallback = || Error::PyprojectToml(path.to_path_buf(), Box::new(source));
    let Ok(pyproject) = info_span!(
        "toml::from_str filesystem required-version pyproject.toml",
        path = %path.display()
    )
    .in_scope(|| toml::from_str::<PyProjectRequiredVersionToml>(content)) else {
        return fallback();
    };

    let required_version = pyproject
        .tool
        .and_then(|tool| tool.uv)
        .and_then(|uv| uv.required_version);
    required_version_mismatch(required_version).unwrap_or_else(fallback)
}

/// On a `uv.toml` settings parse or schema error, check whether top-level `required-version`
/// should take precedence over that error.
fn check_uv_toml_required_version(path: &Path, content: &str, source: Error) -> Error {
    let Ok(uv_toml) = info_span!(
        "toml::from_str filesystem required-version uv.toml",
        path = %path.display()
    )
    .in_scope(|| toml::from_str::<UvRequiredVersionToml>(content)) else {
        return source;
    };
    required_version_mismatch(uv_toml.required_version).unwrap_or(source)
}

/// Validate that an [`Options`] schema is compatible with `uv.toml`.
fn validate_uv_toml(path: &Path, parsed: ParsedOptions) -> Result<Options, Error> {
    let options = &parsed.options;
    // A `required-version` mismatch takes precedence over a schema error.
    if let Some(err) = required_version_mismatch(options.globals.required_version.clone()) {
        return Err(err);
    }
    // Reject `pyproject.toml` tables even if the file has a different name.
    for field in ["project", "tool", "build-system"] {
        if parsed
            .unknown
            .iter()
            .any(|setting| setting.group.is_none() && setting.key == field)
        {
            return Err(Error::PyprojectOnlyField(path.to_path_buf(), field));
        }
    }
    let Options {
        globals: _,
        top_level: _,
        install_mirrors: _,
        publish: _,
        add: _,
        audit: _,
        pip: _,
        cache_keys: _,
        override_dependencies: _,
        exclude_dependencies: _,
        constraint_dependencies: _,
        build_constraint_dependencies: _,
        environments,
        required_environments,
        minimum_libc_version,
        conflicts,
        workspace,
        sources,
        dev_dependencies,
        default_groups,
        dependency_groups,
        managed,
        package,
        build_backend,
    } = options;
    // The `uv.toml` format is not allowed to include any of the following, which are
    // permitted by the schema since they _can_ be included in `pyproject.toml` files.
    if conflicts.is_some() {
        return Err(Error::PyprojectOnlyField(path.to_path_buf(), "conflicts"));
    }
    if workspace.is_some() {
        return Err(Error::PyprojectOnlyField(path.to_path_buf(), "workspace"));
    }
    if sources.is_some() {
        return Err(Error::PyprojectOnlyField(path.to_path_buf(), "sources"));
    }
    if dev_dependencies.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "dev-dependencies",
        ));
    }
    if default_groups.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "default-groups",
        ));
    }
    if dependency_groups.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "dependency-groups",
        ));
    }
    if managed.is_some() {
        return Err(Error::PyprojectOnlyField(path.to_path_buf(), "managed"));
    }
    if package.is_some() {
        return Err(Error::PyprojectOnlyField(path.to_path_buf(), "package"));
    }
    if build_backend.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "build-backend",
        ));
    }
    if environments.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "environments",
        ));
    }
    if required_environments.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "required-environments",
        ));
    }
    if minimum_libc_version.is_some() {
        return Err(Error::PyprojectOnlyField(
            path.to_path_buf(),
            "minimum-libc-version",
        ));
    }
    parsed.warn_unknown(path, &[]);
    Ok(parsed.options)
}

/// Validate that an [`Options`] contains no fields that `uv.toml` would mask
///
/// This is essentially the inverse of [`validate_uv_toml`].
#[allow(deprecated)]
fn warn_uv_toml_masked_fields(options: &Options) {
    let Options {
        globals:
            GlobalOptions {
                required_version,
                system_certs,
                native_tls,
                offline,
                no_cache,
                cache_dir,
                preview,
                python_preference,
                python_downloads,
                concurrent_downloads,
                concurrent_builds,
                concurrent_installs,
                allow_insecure_host,
                http_proxy,
                https_proxy,
                no_proxy,
            },
        top_level:
            ResolverInstallerSchema {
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
                no_build_isolation_package,
                extra_build_dependencies,
                extra_build_variables,
                exclude_newer,
                exclude_newer_package,
                link_mode,
                compile_bytecode,
                no_sources,
                no_sources_package: _,
                require_build_hashes: _,
                upgrade,
                upgrade_package,
                reinstall,
                reinstall_package,
                no_build,
                no_build_package,
                no_binary,
                no_binary_package,
                torch_backend,
            },
        install_mirrors:
            PythonInstallMirrors {
                python_install_mirror,
                pypy_install_mirror,
                graalpy_install_mirror,
                pyodide_install_mirror,
                python_downloads_json_url,
            },
        publish:
            PublishOptions {
                publish_url,
                trusted_publishing,
                attestations,
                check_url,
            },
        add: AddOptions { add_bounds },
        audit: _,
        pip,
        cache_keys,
        override_dependencies,
        exclude_dependencies,
        constraint_dependencies,
        build_constraint_dependencies,
        environments: _,
        required_environments: _,
        minimum_libc_version: _,
        conflicts: _,
        workspace: _,
        sources: _,
        dev_dependencies: _,
        default_groups: _,
        dependency_groups: _,
        managed: _,
        package: _,
        build_backend: _,
    } = options;

    let mut masked_fields = vec![];

    if required_version.is_some() {
        masked_fields.push("required-version");
    }
    if system_certs.is_some() {
        masked_fields.push("system-certs");
    }
    if native_tls.is_some() {
        masked_fields.push("native-tls");
    }
    if offline.is_some() {
        masked_fields.push("offline");
    }
    if no_cache.is_some() {
        masked_fields.push("no-cache");
    }
    if cache_dir.is_some() {
        masked_fields.push("cache-dir");
    }
    match preview {
        Some(PreviewOption::Preview(_)) => masked_fields.push("preview"),
        Some(PreviewOption::PreviewFeatures(_)) => masked_fields.push("preview-features"),
        None => (),
    }
    if python_preference.is_some() {
        masked_fields.push("python-preference");
    }
    if python_downloads.is_some() {
        masked_fields.push("python-downloads");
    }
    if concurrent_downloads.is_some() {
        masked_fields.push("concurrent-downloads");
    }
    if concurrent_builds.is_some() {
        masked_fields.push("concurrent-builds");
    }
    if concurrent_installs.is_some() {
        masked_fields.push("concurrent-installs");
    }
    if allow_insecure_host.is_some() {
        masked_fields.push("allow-insecure-host");
    }
    if http_proxy.is_some() {
        masked_fields.push("http-proxy");
    }
    if https_proxy.is_some() {
        masked_fields.push("https-proxy");
    }
    if no_proxy.is_some() {
        masked_fields.push("no-proxy");
    }
    if index.is_some() {
        masked_fields.push("index");
    }
    if proxy_index.is_some() {
        masked_fields.push("proxy-index");
    }
    if index_url.is_some() {
        masked_fields.push("index-url");
    }
    if extra_index_url.is_some() {
        masked_fields.push("extra-index-url");
    }
    if no_index.is_some() {
        masked_fields.push("no-index");
    }
    if find_links.is_some() {
        masked_fields.push("find-links");
    }
    if index_strategy.is_some() {
        masked_fields.push("index-strategy");
    }
    if keyring_provider.is_some() {
        masked_fields.push("keyring-provider");
    }
    if resolution.is_some() {
        masked_fields.push("resolution");
    }
    if prerelease.is_some() {
        masked_fields.push("prerelease");
    }
    if prerelease_package.is_some() {
        masked_fields.push("prerelease-package");
    }
    if fork_strategy.is_some() {
        masked_fields.push("fork-strategy");
    }
    if dependency_metadata.is_some() {
        masked_fields.push("dependency-metadata");
    }
    if config_settings.is_some() {
        masked_fields.push("config-settings");
    }
    if config_settings_package.is_some() {
        masked_fields.push("config-settings-package");
    }
    if no_build_isolation.is_some() {
        masked_fields.push("no-build-isolation");
    }
    if no_build_isolation_package.is_some() {
        masked_fields.push("no-build-isolation-package");
    }
    if extra_build_dependencies.is_some() {
        masked_fields.push("extra-build-dependencies");
    }
    if extra_build_variables.is_some() {
        masked_fields.push("extra-build-variables");
    }
    if exclude_newer.is_some() {
        masked_fields.push("exclude-newer");
    }
    if exclude_newer_package.is_some() {
        masked_fields.push("exclude-newer-package");
    }
    if link_mode.is_some() {
        masked_fields.push("link-mode");
    }
    if compile_bytecode.is_some() {
        masked_fields.push("compile-bytecode");
    }
    if no_sources.is_some() {
        masked_fields.push("no-sources");
    }
    if upgrade.is_some() {
        masked_fields.push("upgrade");
    }
    if upgrade_package.is_some() {
        masked_fields.push("upgrade-package");
    }
    if reinstall.is_some() {
        masked_fields.push("reinstall");
    }
    if reinstall_package.is_some() {
        masked_fields.push("reinstall-package");
    }
    if no_build.is_some() {
        masked_fields.push("no-build");
    }
    if no_build_package.is_some() {
        masked_fields.push("no-build-package");
    }
    if no_binary.is_some() {
        masked_fields.push("no-binary");
    }
    if no_binary_package.is_some() {
        masked_fields.push("no-binary-package");
    }
    if torch_backend.is_some() {
        masked_fields.push("torch-backend");
    }
    if python_install_mirror.is_some() {
        masked_fields.push("python-install-mirror");
    }
    if pypy_install_mirror.is_some() {
        masked_fields.push("pypy-install-mirror");
    }
    if graalpy_install_mirror.is_some() {
        masked_fields.push("graalpy-install-mirror");
    }
    if pyodide_install_mirror.is_some() {
        masked_fields.push("pyodide-install-mirror");
    }
    if python_downloads_json_url.is_some() {
        masked_fields.push("python-downloads-json-url");
    }
    if publish_url.is_some() {
        masked_fields.push("publish-url");
    }
    if trusted_publishing.is_some() {
        masked_fields.push("trusted-publishing");
    }
    if attestations.is_some() {
        masked_fields.push("attestations");
    }
    if check_url.is_some() {
        masked_fields.push("check-url");
    }
    if add_bounds.is_some() {
        masked_fields.push("add-bounds");
    }
    if pip.is_some() {
        masked_fields.push("pip");
    }
    if cache_keys.is_some() {
        masked_fields.push("cache_keys");
    }
    if override_dependencies.is_some() {
        masked_fields.push("override-dependencies");
    }
    if exclude_dependencies.is_some() {
        masked_fields.push("exclude-dependencies");
    }
    if constraint_dependencies.is_some() {
        masked_fields.push("constraint-dependencies");
    }
    if build_constraint_dependencies.is_some() {
        masked_fields.push("build-constraint-dependencies");
    }
    if !masked_fields.is_empty() {
        let field_listing = masked_fields.join("\n- ");
        warn_user!(
            "Found both a `uv.toml` file and a `[tool.uv]` section in an adjacent `pyproject.toml`. The following fields from `[tool.uv]` will be ignored in favor of the `uv.toml` file:\n- {}",
            field_listing,
        );
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Index(#[from] uv_distribution_types::IndexUrlError),

    #[error(transparent)]
    IndexSettings(#[from] IndexSettingsError),

    #[error("Failed to parse: {}", _0.user_display())]
    PyprojectToml(PathBuf, #[source] Box<toml::de::Error>),

    #[error("Failed to parse: {}", _0.user_display())]
    UvToml(PathBuf, #[source] Box<toml::de::Error>),

    #[error("Failed to parse `{}`. The `{}` field is not allowed in a `uv.toml` file. `{}` is only applicable in the context of a project, and should be placed in a `pyproject.toml` file instead.", _0.user_display(), _1, _1
    )]
    PyprojectOnlyField(PathBuf, &'static str),

    #[error(
        "Required uv version `{required_version}` does not match the running version `{package_version}`"
    )]
    RequiredVersion {
        required_version: RequiredVersion,
        package_version: Version,
    },

    #[error(transparent)]
    InvalidEnvironmentVariable(#[from] InvalidEnvironmentVariable),
}

#[derive(Copy, Clone, Debug)]
pub struct Concurrency {
    pub downloads: Option<NonZeroUsize>,
    pub builds: Option<NonZeroUsize>,
    pub installs: Option<NonZeroUsize>,
    pub cache_reads: Option<NonZeroUsize>,
}

/// Parse an argument default without exposing non-Unicode bytes in diagnostics.
pub fn parse_argument<T, E: fmt::Display>(
    name: &'static str,
    value: &OsStr,
    parse: impl FnOnce(&str) -> Result<T, E>,
) -> Result<T, InvalidEnvironmentVariable> {
    if value.to_str().is_none() {
        return Err(InvalidEnvironmentVariable {
            name,
            value: "<non-UTF-8>".to_string(),
            err: "expected a valid UTF-8 string".to_string(),
        });
    }
    parse_environment_value(name, value, parse)
}

/// An environment variable whose captured value is parsed only when selected by a resolver.
#[derive(Clone)]
pub struct EnvVar<T> {
    // Most variables are unset. Keep the name, value and parser together so each
    // variable takes just one pointer in futures that hold the environment.
    value: Option<Box<EnvValue<T>>>,
}

#[derive(Clone)]
struct EnvValue<T> {
    name: &'static str,
    raw: OsString,
    parse: EnvParser<T>,
}

type EnvParser<T> = fn(&'static str, &OsStr) -> Result<Option<T>, InvalidEnvironmentVariable>;

// Raw values can contain credentials, including in malformed URLs.
impl<T> fmt::Debug for EnvVar<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("EnvVar")
            .field(&self.value.as_ref().map(|value| value.name))
            .finish()
    }
}

impl<T> EnvVar<T> {
    /// Capture a variable whose parser needs the original OS string, e.g. a path or a list.
    pub fn with_parser(name: &'static str, parse: EnvParser<T>) -> Self {
        Self {
            value: std::env::var_os(name).map(|raw| Box::new(EnvValue { name, raw, parse })),
        }
    }

    /// Check whether the variable is present without validating its contents.
    pub fn is_set(&self) -> bool {
        self.value.is_some()
    }

    /// Parse the captured value when this setting is selected.
    pub fn value(&self) -> Result<Option<T>, InvalidEnvironmentVariable> {
        Ok(self.value_with_name()?.map(|(_, value)| value))
    }

    /// Include the variable name when a diagnostic needs to identify the selected source.
    pub fn value_with_name(&self) -> Result<Option<(&'static str, T)>, InvalidEnvironmentVariable> {
        let Some(value) = self.value.as_deref() else {
            return Ok(None);
        };
        Ok((value.parse)(value.name, &value.raw)?.map(|parsed| (value.name, parsed)))
    }

    /// Use the environment only if a higher-priority source did not supply a value.
    pub fn resolve(&self, explicit: Option<T>) -> Result<Option<T>, InvalidEnvironmentVariable> {
        match explicit {
            Some(value) => Ok(Some(value)),
            None => self.value(),
        }
    }
}

impl<T: FromStr> EnvVar<T>
where
    T::Err: fmt::Display,
{
    fn scalar(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_environment_value(name, raw, |value| {
                if value.is_empty() {
                    return Ok(None);
                }
                value.parse::<T>().map(Some)
            })
        })
    }

    /// Parse an argument default, including an explicitly empty value.
    pub fn argument(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_argument(name, raw, str::parse).map(Some)
        })
    }
}

impl<T: ValueEnum> EnvVar<T> {
    /// Parse the same spellings as a command-line value enum.
    pub fn value_enum(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_argument(name, raw, |value| {
                T::from_str(value, false).map(Some).map_err(|_| {
                    let choices = T::value_variants()
                        .iter()
                        .filter_map(ValueEnum::to_possible_value)
                        .filter(|choice| !choice.is_hide_set())
                        .map(|choice| choice.get_name().to_owned())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("expected one of: {choices}")
                })
            })
        })
    }
}

impl EnvVar<PathBuf> {
    /// Parse a non-empty path without requiring Unicode.
    pub fn path(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_environment_path(name, raw).map(Some)
        })
    }
}

impl<T: FromStr> EnvVar<Vec<T>>
where
    T::Err: fmt::Display,
{
    fn whitespace_list(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_environment_value(name, raw, |value| {
                let values = value
                    .split_whitespace()
                    .map(str::parse)
                    .collect::<Result<Vec<T>, _>>()?;
                Ok::<_, T::Err>((!values.is_empty()).then_some(values))
            })
        })
    }
}

impl<T> EnvVar<Vec<T>> {
    /// Resolve a list for which an empty CLI vector means the option was omitted.
    pub fn resolve_list(&self, explicit: Vec<T>) -> Result<Vec<T>, InvalidEnvironmentVariable> {
        Ok(self
            .resolve((!explicit.is_empty()).then_some(explicit))?
            .unwrap_or_default())
    }
}

impl EnvVar<Vec<PackageName>> {
    /// Resolve a package list only when the policy is not set for all packages.
    pub fn resolve_packages(
        &self,
        all: Option<bool>,
        packages: Option<Vec<PackageName>>,
    ) -> Result<Option<Vec<PackageName>>, InvalidEnvironmentVariable> {
        // Either global mode determines the policy without consulting individual packages.
        if all.is_some() {
            return Ok(None);
        }
        self.resolve(packages)
    }
}

impl EnvVar<Duration> {
    fn timeout(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_environment_value(name, raw, |value| {
                if value.is_empty() {
                    return Ok(None);
                }
                value
                    .parse::<u64>()
                    .map(|seconds| Some(Duration::from_secs(seconds)))
                    .map_err(|err| format!("{err}; value should be an integer number of seconds"))
            })
        })
    }
}

pub type EnvFlag = EnvVar<bool>;

impl EnvFlag {
    /// Capture a boolean environment variable.
    pub fn new(name: &'static str) -> Self {
        Self::with_parser(name, |name, raw| {
            parse_environment_value(name, raw, |value| {
                parse_boolish(value).ok_or("expected a boolish value")
            })
            .map(Some)
        })
    }

    pub fn is_enabled(&self) -> Result<bool, InvalidEnvironmentVariable> {
        Ok(self.value()?.unwrap_or_default())
    }

    /// Check whether to warn about an overridden flag.
    pub fn is_enabled_for_warning(&self) -> bool {
        // Only warn for a recognized true value. An overridden setting cannot cause an error.
        self.value
            .as_ref()
            .and_then(|value| value.raw.to_str())
            .and_then(parse_boolish)
            == Some(true)
    }
}

/// Environment defaults for Python download mirrors.
#[derive(Debug, Clone)]
pub struct PythonInstallMirrorEnv {
    python_install_mirror: EnvVar<String>,
    pypy_install_mirror: EnvVar<String>,
    graalpy_install_mirror: EnvVar<String>,
    pyodide_install_mirror: EnvVar<String>,
    pub python_downloads_json_url: EnvVar<String>,
}

impl PythonInstallMirrorEnv {
    pub fn resolve(
        &self,
        args: PythonInstallMirrors,
    ) -> Result<PythonInstallMirrors, InvalidEnvironmentVariable> {
        // A CLI override for one mirror leaves the other environment defaults in effect.
        Ok(PythonInstallMirrors {
            python_install_mirror: self
                .python_install_mirror
                .resolve(args.python_install_mirror)?,
            pypy_install_mirror: self.pypy_install_mirror.resolve(args.pypy_install_mirror)?,
            graalpy_install_mirror: self
                .graalpy_install_mirror
                .resolve(args.graalpy_install_mirror)?,
            pyodide_install_mirror: self
                .pyodide_install_mirror
                .resolve(args.pyodide_install_mirror)?,
            python_downloads_json_url: self
                .python_downloads_json_url
                .resolve(args.python_downloads_json_url)?,
        })
    }

    pub fn value(&self) -> Result<PythonInstallMirrors, InvalidEnvironmentVariable> {
        self.resolve(PythonInstallMirrors::default())
    }
}

/// Options loaded from environment variables.
///
/// Global settings without a CLI override can be parsed at startup. Keep other settings as
/// [`EnvVar`]s so command resolvers can select a source before validating its value.
#[derive(Debug, Clone)]
pub struct EnvironmentOptions {
    proxy_index: EnvVar<String>,
    pub ruff_path: Option<PathBuf>,
    pub ty_path: Option<PathBuf>,
    skip_wheel_filename_check: Option<bool>,
    pub require_metadata_range_requests: Option<bool>,
    hide_build_output: Option<bool>,
    pub python_arch: Option<PythonArchitecture>,
    pub require_build_hashes: EnvFlag,
    pub python_install_bin: EnvFlag,
    pub python_install_registry: EnvFlag,
    pub python_no_registry: EnvFlag,
    pub install_mirrors: PythonInstallMirrorEnv,
    pub log_context: Option<bool>,
    pub lfs: GitLfsSetting,
    pub variants_target: Option<SupportedVariantProperties>,
    pub cuda_driver_version: EnvVar<Version>,
    pub amd_gpu_architecture: EnvVar<AmdGpuArchitecture>,
    pub http_connect_timeout: Duration,
    pub http_read_timeout: Duration,
    upload_http_timeout: EnvVar<Duration>,
    default_upload_http_timeout: Duration,
    pub http_retries: u32,
    pub concurrency: Concurrency,
    #[cfg(feature = "tracing-durations-export")]
    pub tracing_durations_file: Option<PathBuf>,
    pub index_strategy: EnvVar<IndexStrategy>,
    pub keyring_provider: EnvVar<KeyringProviderType>,
    pub resolution: EnvVar<ResolutionMode>,
    pub prerelease: EnvVar<PrereleaseMode>,
    pub fork_strategy: EnvVar<ForkStrategy>,
    pub link_mode: EnvVar<LinkMode>,
    pub torch_backend: EnvVar<TorchMode>,
    pub exclude_newer: EnvVar<ExcludeNewerOverride>,
    pub custom_compile_command: EnvVar<String>,
    pub run_max_recursion_depth: EnvVar<u32>,
    pub python_install_dir: EnvVar<PathBuf>,
    pub python_downloads: EnvVar<PythonDownloads>,
    pub no_project: EnvFlag,
    pub no_default_groups: EnvFlag,
    pub no_sources: EnvFlag,
    pub no_build_isolation: EnvFlag,
    pub no_build: EnvFlag,
    pub no_binary: EnvFlag,
    pub system_python: EnvFlag,
    pub break_system_packages: EnvFlag,
    pub compile_bytecode: EnvFlag,
    pub require_hashes: EnvFlag,
    pub no_verify_hashes: EnvFlag,
    pub frozen: EnvFlag,
    pub locked: EnvFlag,
    pub offline: EnvFlag,
    pub no_sync: EnvFlag,
    pub managed_python: EnvFlag,
    pub no_managed_python: EnvFlag,
    pub native_tls: EnvFlag,
    pub system_certs: EnvFlag,
    pub preview: EnvFlag,
    pub isolated: EnvFlag,
    pub no_progress: EnvFlag,
    pub no_installer_metadata: EnvFlag,
    pub dev: EnvFlag,
    pub no_dev: EnvFlag,
    pub show_resolution: EnvFlag,
    pub no_editable: EnvFlag,
    pub no_install_project: EnvFlag,
    pub no_install_workspace: EnvFlag,
    pub no_install_local: EnvFlag,
    pub only_install_project: EnvFlag,
    pub only_install_workspace: EnvFlag,
    pub only_install_local: EnvFlag,
    pub no_env_file: EnvFlag,
    pub no_group: EnvVar<Vec<GroupName>>,
    pub constraints: EnvVar<Vec<RequirementsInput>>,
    pub overrides: EnvVar<Vec<RequirementsInput>>,
    pub excludes: EnvVar<Vec<RequirementsInput>>,
    pub build_constraints: EnvVar<Vec<RequirementsInput>>,
    pub no_binary_package: EnvVar<Vec<PackageName>>,
    pub no_build_package: EnvVar<Vec<PackageName>>,
    pub no_sources_package: EnvVar<Vec<PackageName>>,
    pub venv_seed: EnvFlag,
    pub venv_clear: EnvFlag,
    pub venv_relocatable: EnvFlag,
    pub init_bare: EnvFlag,
    pub init_build_backend: EnvVar<ProjectBuildBackend>,
    malware_check: EnvFlag,
    malware_check_url: EnvVar<SafeUrl>,
    pub run_recursion_depth: EnvVar<u32>,
    #[cfg(unix)]
    pub run_rlimit_nofile: EnvVar<u32>,
}

impl EnvironmentOptions {
    /// Create a new [`EnvironmentOptions`] from environment variables.
    pub fn new() -> Result<Self, Error> {
        // `UV_REQUEST_TIMEOUT` is the spelling used by uv 0.1.6. An explicit uv timeout
        // takes precedence over the generic `HTTP_TIMEOUT` fallback.
        let http_read_timeout = [
            EnvVars::UV_HTTP_TIMEOUT,
            EnvVars::UV_REQUEST_TIMEOUT,
            EnvVars::HTTP_TIMEOUT,
        ]
        .into_iter()
        .find_map(|name| EnvVar::timeout(name).value().transpose())
        .transpose()?;

        Ok(Self {
            proxy_index: EnvVar::scalar(EnvVars::UV_PROXY_INDEX),
            require_build_hashes: EnvFlag::new(EnvVars::UV_REQUIRE_BUILD_HASHES),
            ruff_path: parse_path_environment_variable(EnvVars::RUFF),
            ty_path: parse_path_environment_variable(EnvVars::TY),
            skip_wheel_filename_check: parse_boolish_environment_variable(
                EnvVars::UV_SKIP_WHEEL_FILENAME_CHECK,
            )?,
            require_metadata_range_requests: parse_boolish_environment_variable(
                EnvVars::UV_REQUIRE_METADATA_RANGE_REQUESTS,
            )?,
            hide_build_output: parse_boolish_environment_variable(EnvVars::UV_HIDE_BUILD_OUTPUT)?,
            python_arch: EnvVar::scalar(EnvVars::UV_PYTHON_ARCH).value()?,
            python_install_bin: EnvFlag::new(EnvVars::UV_PYTHON_INSTALL_BIN),
            python_install_registry: EnvFlag::new(EnvVars::UV_PYTHON_INSTALL_REGISTRY),
            python_no_registry: EnvFlag::new(EnvVars::UV_PYTHON_NO_REGISTRY),
            concurrency: Concurrency {
                downloads: EnvVar::scalar(EnvVars::UV_CONCURRENT_DOWNLOADS).value()?,
                builds: EnvVar::scalar(EnvVars::UV_CONCURRENT_BUILDS).value()?,
                installs: EnvVar::scalar(EnvVars::UV_CONCURRENT_INSTALLS).value()?,
                cache_reads: EnvVar::scalar(EnvVars::UV_CONCURRENT_CACHE_READS).value()?,
            },
            install_mirrors: PythonInstallMirrorEnv {
                python_install_mirror: EnvVar::scalar(EnvVars::UV_PYTHON_INSTALL_MIRROR),
                pypy_install_mirror: EnvVar::scalar(EnvVars::UV_PYPY_INSTALL_MIRROR),
                graalpy_install_mirror: EnvVar::scalar(EnvVars::UV_GRAALPY_INSTALL_MIRROR),
                pyodide_install_mirror: EnvVar::scalar(EnvVars::UV_PYODIDE_INSTALL_MIRROR),
                python_downloads_json_url: EnvVar::scalar(EnvVars::UV_PYTHON_DOWNLOADS_JSON_URL),
            },
            log_context: parse_boolish_environment_variable(EnvVars::UV_LOG_CONTEXT)?,
            lfs: GitLfsSetting::from_environment(parse_boolish_environment_variable(
                EnvVars::UV_GIT_LFS,
            )),
            variants_target: None,
            cuda_driver_version: EnvVar::scalar(EnvVars::UV_CUDA_DRIVER_VERSION),
            amd_gpu_architecture: EnvVar::scalar(EnvVars::UV_AMD_GPU_ARCHITECTURE),
            upload_http_timeout: EnvVar::timeout(EnvVars::UV_UPLOAD_HTTP_TIMEOUT),
            default_upload_http_timeout: http_read_timeout.unwrap_or(DEFAULT_READ_TIMEOUT_UPLOAD),
            http_read_timeout: http_read_timeout.unwrap_or(DEFAULT_READ_TIMEOUT),
            http_connect_timeout: EnvVar::timeout(EnvVars::UV_HTTP_CONNECT_TIMEOUT)
                .value()?
                .unwrap_or(DEFAULT_CONNECT_TIMEOUT),
            http_retries: EnvVar::scalar(EnvVars::UV_HTTP_RETRIES)
                .value()?
                .unwrap_or(uv_client::DEFAULT_RETRIES),
            #[cfg(feature = "tracing-durations-export")]
            tracing_durations_file: parse_path_environment_variable(
                EnvVars::TRACING_DURATIONS_FILE,
            ),
            index_strategy: EnvVar::value_enum(EnvVars::UV_INDEX_STRATEGY),
            keyring_provider: EnvVar::value_enum(EnvVars::UV_KEYRING_PROVIDER),
            resolution: EnvVar::value_enum(EnvVars::UV_RESOLUTION),
            prerelease: EnvVar::value_enum(EnvVars::UV_PRERELEASE),
            fork_strategy: EnvVar::value_enum(EnvVars::UV_FORK_STRATEGY),
            link_mode: EnvVar::value_enum(EnvVars::UV_LINK_MODE),
            torch_backend: EnvVar::value_enum(EnvVars::UV_TORCH_BACKEND),
            exclude_newer: EnvVar::argument(EnvVars::UV_EXCLUDE_NEWER),
            custom_compile_command: EnvVar::argument(EnvVars::UV_CUSTOM_COMPILE_COMMAND),
            run_max_recursion_depth: EnvVar::argument(EnvVars::UV_RUN_MAX_RECURSION_DEPTH),
            python_install_dir: EnvVar::path(EnvVars::UV_PYTHON_INSTALL_DIR),
            python_downloads: EnvVar::argument(EnvVars::UV_PYTHON_DOWNLOADS),
            no_project: EnvFlag::new(EnvVars::UV_NO_PROJECT),
            no_default_groups: EnvFlag::new(EnvVars::UV_NO_DEFAULT_GROUPS),
            no_sources: EnvFlag::new(EnvVars::UV_NO_SOURCES),
            no_build_isolation: EnvFlag::new(EnvVars::UV_NO_BUILD_ISOLATION),
            no_build: EnvFlag::new(EnvVars::UV_NO_BUILD),
            no_binary: EnvFlag::new(EnvVars::UV_NO_BINARY),
            system_python: EnvFlag::new(EnvVars::UV_SYSTEM_PYTHON),
            break_system_packages: EnvFlag::new(EnvVars::UV_BREAK_SYSTEM_PACKAGES),
            compile_bytecode: EnvFlag::new(EnvVars::UV_COMPILE_BYTECODE),
            require_hashes: EnvFlag::new(EnvVars::UV_REQUIRE_HASHES),
            no_verify_hashes: EnvFlag::new(EnvVars::UV_NO_VERIFY_HASHES),
            frozen: EnvFlag::new(EnvVars::UV_FROZEN),
            locked: EnvFlag::new(EnvVars::UV_LOCKED),
            offline: EnvFlag::new(EnvVars::UV_OFFLINE),
            no_sync: EnvFlag::new(EnvVars::UV_NO_SYNC),
            managed_python: EnvFlag::new(EnvVars::UV_MANAGED_PYTHON),
            no_managed_python: EnvFlag::new(EnvVars::UV_NO_MANAGED_PYTHON),
            native_tls: EnvFlag::new(EnvVars::UV_NATIVE_TLS),
            system_certs: EnvFlag::new(EnvVars::UV_SYSTEM_CERTS),
            preview: EnvFlag::new(EnvVars::UV_PREVIEW),
            isolated: EnvFlag::new(EnvVars::UV_ISOLATED),
            no_progress: EnvFlag::new(EnvVars::UV_NO_PROGRESS),
            no_installer_metadata: EnvFlag::new(EnvVars::UV_NO_INSTALLER_METADATA),
            dev: EnvFlag::new(EnvVars::UV_DEV),
            no_dev: EnvFlag::new(EnvVars::UV_NO_DEV),
            show_resolution: EnvFlag::new(EnvVars::UV_SHOW_RESOLUTION),
            no_editable: EnvFlag::new(EnvVars::UV_NO_EDITABLE),
            no_install_project: EnvFlag::new(EnvVars::UV_NO_INSTALL_PROJECT),
            no_install_workspace: EnvFlag::new(EnvVars::UV_NO_INSTALL_WORKSPACE),
            no_install_local: EnvFlag::new(EnvVars::UV_NO_INSTALL_LOCAL),
            only_install_project: EnvFlag::new(EnvVars::UV_ONLY_INSTALL_PROJECT),
            only_install_workspace: EnvFlag::new(EnvVars::UV_ONLY_INSTALL_WORKSPACE),
            only_install_local: EnvFlag::new(EnvVars::UV_ONLY_INSTALL_LOCAL),
            no_env_file: EnvFlag::new(EnvVars::UV_NO_ENV_FILE),
            no_group: EnvVar::whitespace_list(EnvVars::UV_NO_GROUP),
            constraints: EnvVar::whitespace_list(EnvVars::UV_CONSTRAINT),
            overrides: EnvVar::whitespace_list(EnvVars::UV_OVERRIDE),
            excludes: EnvVar::whitespace_list(EnvVars::UV_EXCLUDE),
            build_constraints: EnvVar::whitespace_list(EnvVars::UV_BUILD_CONSTRAINT),
            no_binary_package: EnvVar::whitespace_list(EnvVars::UV_NO_BINARY_PACKAGE),
            no_build_package: EnvVar::whitespace_list(EnvVars::UV_NO_BUILD_PACKAGE),
            no_sources_package: EnvVar::whitespace_list(EnvVars::UV_NO_SOURCES_PACKAGE),
            venv_seed: EnvFlag::new(EnvVars::UV_VENV_SEED),
            venv_clear: EnvFlag::new(EnvVars::UV_VENV_CLEAR),
            venv_relocatable: EnvFlag::new(EnvVars::UV_VENV_RELOCATABLE),
            init_bare: EnvFlag::new(EnvVars::UV_INIT_BARE),
            init_build_backend: EnvVar::with_parser(EnvVars::UV_INIT_BUILD_BACKEND, |name, raw| {
                parse_environment_value(name, raw, |value| {
                    if value.is_empty() {
                        return Ok(None);
                    }
                    ProjectBuildBackend::from_str(value, false).map(Some)
                })
            }),
            malware_check: EnvFlag::new(EnvVars::UV_MALWARE_CHECK),
            malware_check_url: EnvVar::scalar(EnvVars::UV_MALWARE_CHECK_URL),
            run_recursion_depth: EnvVar::scalar(EnvVars::UV_RUN_RECURSION_DEPTH),
            #[cfg(unix)]
            run_rlimit_nofile: EnvVar::scalar(EnvVars::UV_RUN_RLIMIT_NOFILE),
        })
    }

    /// Resolve the HTTP timeout for publishing.
    pub fn http_read_timeout_upload(&self) -> Result<Duration, InvalidEnvironmentVariable> {
        // Reqwest uses the read timeout for uploads, so only apply the override when publishing.
        Ok(self
            .upload_http_timeout
            .value()?
            .unwrap_or(self.default_upload_http_timeout))
    }
}

/// Parse a path environment variable.
fn parse_path_environment_variable(name: &'static str) -> Option<PathBuf> {
    let value = std::env::var_os(name)?;

    if value.is_empty() {
        return None;
    }

    Some(PathBuf::from(value))
}

/// Populate the [`EnvironmentFlags`] from the given [`EnvironmentOptions`].
impl From<&EnvironmentOptions> for EnvironmentFlags {
    fn from(options: &EnvironmentOptions) -> Self {
        let mut flags = Self::empty();
        if options.skip_wheel_filename_check == Some(true) {
            flags.insert(Self::SKIP_WHEEL_FILENAME_CHECK);
        }
        if options.hide_build_output == Some(true) {
            flags.insert(Self::HIDE_BUILD_OUTPUT);
        }
        flags
    }
}
