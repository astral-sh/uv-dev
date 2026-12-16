//! Resolve environment defaults after parsing command-line arguments.

use std::ffi::OsStr;
use std::fmt::Display;
use std::path::PathBuf;

use clap_lex::OsStrExt;
use uv_normalize::PackageName;
use uv_settings::{EnvFlag, EnvVar, EnvironmentOptions, parse_argument};
use uv_static::{EnvVars, InvalidEnvironmentVariable, parse_environment_path};

#[cfg(feature = "self-update")]
use crate::SelfUpdateArgs;
use crate::options::{ArgumentError, flag as cli_flag};
use crate::{
    BreakSystemPackagesArgs, CompileBytecodeArgs, HashCheckingArgs, IndexArgs, Maybe, PublishArgs,
    PythonInstallCompileBytecodeArgs, RegistryClientArgs, TopLevelArgs, parse_default_index,
    parse_extra_index_url, parse_find_links, parse_index_url, parse_indices, parse_insecure_host,
};

type Result<T, E = ArgumentError> = std::result::Result<T, E>;

fn delimited<T, E: Display>(
    name: &'static str,
    value: &OsStr,
    delimiter: &str,
    parse: impl Fn(&str) -> Result<T, E>,
) -> Result<Option<Vec<T>>, InvalidEnvironmentVariable> {
    value
        .split(delimiter)
        .map(|item| parse_argument(name, item, &parse))
        .collect::<Result<_, _>>()
        .map(Some)
}

/// A one-way switch is either present on the command line or left to the environment.
pub(crate) fn flag(cli: bool, variable: &EnvFlag) -> Result<bool> {
    Ok(variable.resolve(cli.then_some(true))?.unwrap_or_default())
}

/// Reject an explicit flag if a conflicting flag is set in the environment.
pub(crate) fn check_conflict(flag: &str, variable: &EnvFlag) -> Result<()> {
    // Clap rejects `UV_NO_SOURCES=false uv sync --frozen` because it treats `--no-sources`
    // as present even when its value is false. For compatibility, we check for presence
    // here too. In the future, we may only report conflicts when the flag is enabled.
    if let Some((name, _)) = variable.value_with_name()? {
        return Err(ArgumentError(format!(
            "the argument `--{flag}` cannot be used with `{name}` (environment variable)"
        )));
    }
    Ok(())
}

/// Resolve a flag that applies to all packages and has a per-package counterpart.
///
/// For example, `--no-build-isolation` disables build isolation for every package,
/// while `--no-build-isolation-package numpy` disables it only for `numpy`.
pub(crate) fn package_flag(
    cli: Option<bool>,
    variable: &EnvFlag,
    packages: &[PackageName],
) -> Result<Option<bool>> {
    let value = variable.resolve(cli)?;
    // An explicit false clears package lists from configuration. It must not clear
    // packages selected on the command line when it comes from the environment.
    if cli.is_none() && value == Some(false) && !packages.is_empty() {
        return Ok(None);
    }
    Ok(value)
}

/// The `--system` and `--no-system` flags, which have command-specific help and conflicts.
pub(crate) struct SystemPythonArgs {
    pub(crate) system: bool,
    pub(crate) no_system: bool,
}

impl SystemPythonArgs {
    /// Resolve the command-line flags and `UV_SYSTEM_PYTHON` before applying workspace settings.
    pub(crate) fn resolve(self, environment: &EnvironmentOptions) -> Result<SystemPython> {
        let explicit = cli_flag(self.system, self.no_system, "system")?;
        Ok(SystemPython(environment.system_python.resolve(explicit)?))
    }
}

/// Whether to restrict Python discovery to system interpreters.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SystemPython(Option<bool>);

impl SystemPython {
    /// Return `None` if neither the command line nor the environment specifies a value.
    pub(crate) fn is_enabled(self) -> Option<bool> {
        self.0
    }
}

impl BreakSystemPackagesArgs {
    /// Resolve the command-line flags and `UV_BREAK_SYSTEM_PACKAGES`.
    pub(crate) fn resolve(self, environment: &EnvironmentOptions) -> Result<BreakSystemPackages> {
        let explicit = cli_flag(
            self.break_system_packages,
            self.no_break_system_packages,
            "break-system-packages",
        )?;
        Ok(BreakSystemPackages(
            environment.break_system_packages.resolve(explicit)?,
        ))
    }
}

/// Whether uv may modify an externally managed Python installation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BreakSystemPackages(Option<bool>);

impl BreakSystemPackages {
    /// Return `None` if neither the command line nor the environment specifies a value.
    pub(crate) fn is_enabled(self) -> Option<bool> {
        self.0
    }
}

impl From<PythonInstallCompileBytecodeArgs> for CompileBytecodeArgs {
    fn from(args: PythonInstallCompileBytecodeArgs) -> Self {
        Self {
            compile_bytecode: args.compile_bytecode,
            no_compile_bytecode: args.no_compile_bytecode,
        }
    }
}

impl CompileBytecodeArgs {
    /// Resolve the command-line flags and `UV_COMPILE_BYTECODE`.
    pub(crate) fn resolve(&self, environment: &EnvironmentOptions) -> Result<CompileBytecode> {
        let explicit = cli_flag(
            self.compile_bytecode,
            self.no_compile_bytecode,
            "compile-bytecode",
        )?;
        Ok(CompileBytecode(
            environment.compile_bytecode.resolve(explicit)?,
        ))
    }
}

/// Whether to compile Python files to bytecode after installation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CompileBytecode(Option<bool>);

impl CompileBytecode {
    /// Return `None` if neither the command line nor the environment specifies a value.
    pub(crate) fn is_enabled(self) -> Option<bool> {
        self.0
    }
}

impl HashCheckingArgs {
    pub(crate) fn require_hashes(&self, environment: &EnvironmentOptions) -> Result<Option<bool>> {
        let explicit = cli_flag(
            self.require_hashes,
            self.no_require_hashes,
            "require-hashes",
        )?;
        Ok(environment.require_hashes.resolve(explicit)?)
    }

    pub(crate) fn verify_hashes(&self, environment: &EnvironmentOptions) -> Result<Option<bool>> {
        let explicit = cli_flag(self.no_verify_hashes, self.verify_hashes, "verify-hashes")?;
        let disabled = environment.no_verify_hashes.resolve(explicit)?;
        Ok(disabled.map(|value| !value))
    }
}

pub(crate) fn python(cli: Option<Maybe<String>>) -> Result<Option<String>> {
    Ok(EnvVar::argument(EnvVars::UV_PYTHON)
        .resolve(cli)?
        .and_then(Maybe::into_option))
}

// Some repeatable options accept a single argument from the environment, including spaces.
fn single_argument(
    name: &'static str,
    value: &OsStr,
) -> Result<Option<Vec<String>>, InvalidEnvironmentVariable> {
    parse_argument(name, value, str::parse).map(|value| Some(vec![value]))
}

pub(crate) fn targets(cli: Vec<String>) -> Result<Vec<String>> {
    Ok(EnvVar::with_parser(EnvVars::UV_PYTHON, single_argument).resolve_list(cli)?)
}

impl TopLevelArgs {
    /// Apply defaults needed before switching directories or looking for configuration files.
    pub fn resolve_environment(&mut self) -> Result<()> {
        self.no_config = flag(self.no_config, &EnvFlag::new(EnvVars::UV_NO_CONFIG))?;
        self.config_file =
            EnvVar::path(EnvVars::UV_CONFIG_FILE).resolve(self.config_file.take())?;
        let args = &mut self.global_args;
        args.directory = EnvVar::path(EnvVars::UV_WORKING_DIR).resolve(args.directory.take())?;
        args.project = EnvVar::path(EnvVars::UV_PROJECT).resolve(args.project.take())?;
        args.variants_target =
            EnvVar::path(EnvVars::UV_VARIANTS_TARGET).resolve(args.variants_target.take())?;
        args.python_preference =
            EnvVar::value_enum(EnvVars::UV_PYTHON_PREFERENCE).resolve(args.python_preference)?;
        args.allow_insecure_host = EnvVar::with_parser(EnvVars::UV_INSECURE_HOST, |name, value| {
            delimited(name, value, " ", parse_insecure_host)
        })
        .resolve(args.allow_insecure_host.take())?;
        if !args.preview && !args.no_preview {
            args.preview_features =
                EnvVar::with_parser(EnvVars::UV_PREVIEW_FEATURES, |name, value| {
                    delimited(name, value, ",", str::parse)
                })
                .resolve_list(std::mem::take(&mut args.preview_features))?;
        }
        Ok(())
    }
}

pub(crate) fn env_files(cli: Vec<String>, disabled: bool) -> Result<Vec<String>> {
    if disabled {
        return Ok(cli);
    }
    Ok(EnvVar::with_parser(EnvVars::UV_ENV_FILE, single_argument).resolve_list(cli)?)
}

pub(crate) fn tool_env_files(cli: Vec<PathBuf>, disabled: bool) -> Result<Vec<PathBuf>> {
    if disabled {
        return Ok(cli);
    }
    Ok(EnvVar::with_parser(EnvVars::UV_ENV_FILE, |name, value| {
        value
            .split(" ")
            .map(|path| parse_environment_path(name, path))
            .collect::<Result<_, _>>()
            .map(Some)
    })
    .resolve_list(cli)?)
}

fn invalid_url(
    InvalidEnvironmentVariable { name, .. }: InvalidEnvironmentVariable,
) -> ArgumentError {
    // Both the input and the URL parser's error can contain credentials.
    ArgumentError(format!("Failed to parse environment variable `{name}`"))
}

impl RegistryClientArgs {
    pub(crate) fn resolve(self, environment: &EnvironmentOptions) -> Result<Self> {
        Ok(Self {
            index_strategy: environment.index_strategy.resolve(self.index_strategy)?,
            keyring_provider: environment
                .keyring_provider
                .resolve(self.keyring_provider)?,
        })
    }
}

impl IndexArgs {
    pub(crate) fn with_environment(mut self) -> Result<Self> {
        self.index = EnvVar::with_parser(EnvVars::UV_INDEX, |name, value| {
            parse_argument(name, value, parse_indices).map(|indices| Some(vec![indices]))
        })
        .resolve(self.index)
        .map_err(invalid_url)?;
        self.default_index = EnvVar::with_parser(EnvVars::UV_DEFAULT_INDEX, |name, value| {
            parse_argument(name, value, parse_default_index).map(Some)
        })
        .resolve(self.default_index)
        .map_err(invalid_url)?;
        self.index_url = EnvVar::with_parser(EnvVars::UV_INDEX_URL, |name, value| {
            parse_argument(name, value, parse_index_url).map(Some)
        })
        .resolve(self.index_url)
        .map_err(invalid_url)?;
        self.extra_index_url = EnvVar::with_parser(EnvVars::UV_EXTRA_INDEX_URL, |name, value| {
            delimited(name, value, " ", parse_extra_index_url)
        })
        .resolve(self.extra_index_url)
        .map_err(invalid_url)?;
        self.find_links = EnvVar::with_parser(EnvVars::UV_FIND_LINKS, |name, value| {
            delimited(name, value, ",", parse_find_links)
        })
        .resolve(self.find_links)
        .map_err(invalid_url)?;
        Ok(self)
    }
}

impl PublishArgs {
    pub(crate) fn with_environment(mut self, environment: &EnvironmentOptions) -> Result<Self> {
        self.token = EnvVar::argument(EnvVars::UV_PUBLISH_TOKEN).resolve(self.token)?;
        self.username = EnvVar::argument(EnvVars::UV_PUBLISH_USERNAME).resolve(self.username)?;
        self.password = EnvVar::argument(EnvVars::UV_PUBLISH_PASSWORD).resolve(self.password)?;
        self.index = EnvVar::argument(EnvVars::UV_PUBLISH_INDEX).resolve(self.index)?;
        self.publish_url = EnvVar::argument(EnvVars::UV_PUBLISH_URL)
            .resolve(self.publish_url)
            .map_err(invalid_url)?;
        self.check_url = EnvVar::argument(EnvVars::UV_PUBLISH_CHECK_URL)
            .resolve(self.check_url)
            .map_err(invalid_url)?;
        // Different credential types and upload destinations are mutually exclusive across
        // all sources. Silently dropping one could send credentials to an unintended host.
        if self.token.is_some() && (self.username.is_some() || self.password.is_some()) {
            return Err(ArgumentError(
                "A publish token cannot be used with a username or password".to_string(),
            ));
        }
        if self.index.is_some() && (self.publish_url.is_some() || self.check_url.is_some()) {
            return Err(ArgumentError(
                "A publish index cannot be used with a publish URL or check URL".to_string(),
            ));
        }
        self.keyring_provider = environment
            .keyring_provider
            .resolve(self.keyring_provider)?;
        self.no_attestations = flag(
            self.no_attestations,
            &EnvVar::argument(EnvVars::UV_PUBLISH_NO_ATTESTATIONS),
        )?;
        if !self.no_attestations {
            self.attestations =
                EnvVar::value_enum(EnvVars::UV_PUBLISH_ATTESTATIONS).resolve(self.attestations)?;
        }
        Ok(self)
    }
}

#[cfg(feature = "self-update")]
impl SelfUpdateArgs {
    /// Apply the default GitHub token.
    pub fn with_environment(mut self) -> Result<Self> {
        self.token = EnvVar::argument(EnvVars::UV_GITHUB_TOKEN).resolve(self.token)?;
        Ok(self)
    }
}
