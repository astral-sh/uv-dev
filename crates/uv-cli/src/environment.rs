//! Resolve environment defaults after parsing command-line arguments.

use std::ffi::OsStr;
use std::fmt::Display;
use std::path::PathBuf;
use std::str::FromStr;

use clap::ValueEnum;
use clap_lex::OsStrExt;
use uv_normalize::PackageName;
use uv_static::{
    EnvVars, InvalidEnvironmentVariable, parse_boolish_environment_variable,
    parse_environment_path, parse_environment_value, path_from_env,
};

#[cfg(feature = "self-update")]
use crate::SelfUpdateArgs;
use crate::options::{self, ArgumentError};
use crate::{
    HashCheckingArgs, IndexArgs, Maybe, PublishArgs, TopLevelArgs, parse_default_index,
    parse_extra_index_url, parse_find_links, parse_index_url, parse_indices, parse_insecure_host,
};

type Result<T, E = ArgumentError> = std::result::Result<T, E>;

fn resolve<T, E: Display>(
    cli: Option<T>,
    name: &'static str,
    parse: impl FnOnce(&str) -> Result<T, E>,
) -> Result<Option<T>, InvalidEnvironmentVariable> {
    match cli {
        // An explicitly empty argument can clear the environment default.
        Some(value) => Ok(Some(value)),
        None => std::env::var_os(name)
            .as_deref()
            .map(|value| parse_argument(name, value, parse))
            .transpose(),
    }
}

fn parse_argument<T, E: Display>(
    name: &'static str,
    value: &OsStr,
    parse: impl FnOnce(&str) -> Result<T, E>,
) -> Result<T, InvalidEnvironmentVariable> {
    // Like clap, reject non-Unicode arguments without printing their raw bytes.
    if value.to_str().is_none() {
        return Err(InvalidEnvironmentVariable {
            name,
            value: "<non-UTF-8>".to_string(),
            err: "expected a valid UTF-8 string".to_string(),
        });
    }
    parse_environment_value(name, value, parse)
}

fn delimited<T, E: Display>(
    cli: Option<Vec<T>>,
    name: &'static str,
    delimiter: &str,
    parse: impl Fn(&str) -> Result<T, E>,
) -> Result<Option<Vec<T>>, InvalidEnvironmentVariable> {
    if cli.is_some() {
        return Ok(cli);
    }
    std::env::var_os(name)
        .map(|value| {
            value
                .split(delimiter)
                .map(|item| parse_argument(name, item, &parse))
                .collect()
        })
        .transpose()
}

pub(crate) fn value<T: FromStr>(cli: Option<T>, name: &'static str) -> Result<Option<T>>
where
    T::Err: Display,
{
    resolve(cli, name, str::parse).map_err(ArgumentError::from)
}

pub(crate) fn value_enum<T: ValueEnum>(cli: Option<T>, name: &'static str) -> Result<Option<T>> {
    resolve(cli, name, |value| {
        T::from_str(value, false).map_err(|_| {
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
    .map_err(ArgumentError::from)
}

pub(crate) fn path(cli: Option<PathBuf>, name: &'static str) -> Result<Option<PathBuf>> {
    match cli {
        Some(value) => Ok(Some(value)),
        None => path_from_env(name).map_err(ArgumentError::from),
    }
}

pub(crate) fn flag(cli: bool, name: &'static str) -> Result<bool> {
    Ok(cli || parse_boolish_environment_variable(name)?.unwrap_or_default())
}

/// Reject an explicit flag if a conflicting flag is set in the environment.
pub(crate) fn check_conflict(flag: &str, name: &'static str) -> Result<()> {
    // Clap rejects `UV_NO_SOURCES=false uv sync --frozen` because it treats `--no-sources`
    // as present even when its value is false. For compatibility, we check for presence
    // here too. In the future, we may only report conflicts when the flag is enabled.
    if parse_boolish_environment_variable(name)?.is_some() {
        return Err(ArgumentError::Message(format!(
            "the argument `--{flag}` cannot be used with `{name}` (environment variable)"
        )));
    }
    Ok(())
}

/// Resolve a pair of opposite CLI flags with a shared environment default.
pub(crate) fn flag_with_env(
    yes: bool,
    no: bool,
    name: &str,
    variable: &'static str,
) -> Result<Option<bool>> {
    if let Some(value) = options::flag(yes, no, name)? {
        return Ok(Some(value));
    }
    Ok(parse_boolish_environment_variable(variable)?)
}

/// Resolve a flag that applies to all packages and has a per-package counterpart.
///
/// For example, `--no-build-isolation` disables build isolation for every package,
/// while `--no-build-isolation-package numpy` disables it only for `numpy`.
pub(crate) fn package_flag(
    cli: Option<bool>,
    name: &'static str,
    packages: &[PackageName],
) -> Result<Option<bool>> {
    let value = match cli {
        Some(value) => Some(value),
        None => parse_boolish_environment_variable(name)?,
    };
    // An explicit false clears package lists from configuration. It must not clear
    // packages selected on the command line when it comes from the environment.
    if cli.is_none() && value == Some(false) && !packages.is_empty() {
        return Ok(None);
    }
    Ok(value)
}

pub(crate) fn system(system: bool, no_system: bool) -> Result<Option<bool>> {
    flag_with_env(system, no_system, "system", EnvVars::UV_SYSTEM_PYTHON)
}

pub(crate) fn break_system_packages(allow: bool, disallow: bool) -> Result<Option<bool>> {
    flag_with_env(
        allow,
        disallow,
        "break-system-packages",
        EnvVars::UV_BREAK_SYSTEM_PACKAGES,
    )
}

pub(crate) fn compile_bytecode(compile: bool, no_compile: bool) -> Result<Option<bool>> {
    flag_with_env(
        compile,
        no_compile,
        "compile-bytecode",
        EnvVars::UV_COMPILE_BYTECODE,
    )
}

impl HashCheckingArgs {
    pub(crate) fn require_hashes(&self) -> Result<Option<bool>> {
        flag_with_env(
            self.require_hashes,
            self.no_require_hashes,
            "require-hashes",
            EnvVars::UV_REQUIRE_HASHES,
        )
    }

    pub(crate) fn verify_hashes(&self) -> Result<Option<bool>> {
        let disabled = flag_with_env(
            self.no_verify_hashes,
            self.verify_hashes,
            "verify-hashes",
            EnvVars::UV_NO_VERIFY_HASHES,
        )?;
        Ok(disabled.map(|value| !value))
    }
}

pub(crate) fn python(cli: Option<Maybe<String>>) -> Result<Option<String>> {
    Ok(value(cli, EnvVars::UV_PYTHON)?.and_then(Maybe::into_option))
}

pub(crate) fn targets(cli: Vec<String>) -> Result<Vec<String>> {
    if cli.is_empty() {
        Ok(value(None, EnvVars::UV_PYTHON)?.into_iter().collect())
    } else {
        Ok(cli)
    }
}

impl TopLevelArgs {
    /// Apply defaults needed before switching directories or looking for configuration files.
    pub fn resolve_environment(&mut self) -> Result<()> {
        self.no_config = flag(self.no_config, EnvVars::UV_NO_CONFIG)?;
        self.config_file = path(self.config_file.take(), EnvVars::UV_CONFIG_FILE)?;
        let args = &mut self.global_args;
        args.directory = path(args.directory.take(), EnvVars::UV_WORKING_DIR)?;
        args.project = path(args.project.take(), EnvVars::UV_PROJECT)?;
        args.variants_target = path(args.variants_target.take(), EnvVars::UV_VARIANTS_TARGET)?;
        args.python_preference = value_enum(args.python_preference, EnvVars::UV_PYTHON_PREFERENCE)?;
        args.allow_insecure_host = delimited(
            args.allow_insecure_host.take(),
            EnvVars::UV_INSECURE_HOST,
            " ",
            parse_insecure_host,
        )?;
        if args.preview_features.is_empty() && !args.preview && !args.no_preview {
            args.preview_features =
                delimited(None, EnvVars::UV_PREVIEW_FEATURES, ",", str::parse)?.unwrap_or_default();
        }
        Ok(())
    }
}

pub(crate) fn env_files(cli: Vec<String>, disabled: bool) -> Result<Vec<String>> {
    if disabled || !cli.is_empty() {
        return Ok(cli);
    }
    Ok(value(None, EnvVars::UV_ENV_FILE)?.into_iter().collect())
}

pub(crate) fn tool_env_files(cli: Vec<PathBuf>, disabled: bool) -> Result<Vec<PathBuf>> {
    if disabled || !cli.is_empty() {
        return Ok(cli);
    }
    let Some(value) = std::env::var_os(EnvVars::UV_ENV_FILE) else {
        return Ok(cli);
    };
    value
        .split(" ")
        .map(|path| parse_environment_path(EnvVars::UV_ENV_FILE, path).map_err(ArgumentError::from))
        .collect()
}

fn invalid_url(
    InvalidEnvironmentVariable { name, .. }: InvalidEnvironmentVariable,
) -> ArgumentError {
    // Both the input and the URL parser's error can contain credentials.
    ArgumentError::Message(format!("Failed to parse environment variable `{name}`"))
}

impl IndexArgs {
    pub(crate) fn with_environment(mut self) -> Result<Self> {
        self.index = resolve(self.index, EnvVars::UV_INDEX, |value| {
            parse_indices(value).map(|indices| vec![indices])
        })
        .map_err(invalid_url)?;
        self.default_index = resolve(
            self.default_index,
            EnvVars::UV_DEFAULT_INDEX,
            parse_default_index,
        )
        .map_err(invalid_url)?;
        self.index_url =
            resolve(self.index_url, EnvVars::UV_INDEX_URL, parse_index_url).map_err(invalid_url)?;
        self.extra_index_url = delimited(
            self.extra_index_url,
            EnvVars::UV_EXTRA_INDEX_URL,
            " ",
            parse_extra_index_url,
        )
        .map_err(invalid_url)?;
        self.find_links = delimited(
            self.find_links,
            EnvVars::UV_FIND_LINKS,
            ",",
            parse_find_links,
        )
        .map_err(invalid_url)?;
        Ok(self)
    }
}

impl PublishArgs {
    pub(crate) fn with_environment(mut self) -> Result<Self> {
        self.token = value(self.token, EnvVars::UV_PUBLISH_TOKEN)?;
        self.username = value(self.username, EnvVars::UV_PUBLISH_USERNAME)?;
        self.password = value(self.password, EnvVars::UV_PUBLISH_PASSWORD)?;
        self.index = value(self.index, EnvVars::UV_PUBLISH_INDEX)?;
        self.publish_url =
            resolve(self.publish_url, EnvVars::UV_PUBLISH_URL, str::parse).map_err(invalid_url)?;
        self.check_url = resolve(self.check_url, EnvVars::UV_PUBLISH_CHECK_URL, str::parse)
            .map_err(invalid_url)?;
        // Different credential types and upload destinations are mutually exclusive across
        // all sources. Silently dropping one could send credentials to an unintended host.
        if self.token.is_some() && (self.username.is_some() || self.password.is_some()) {
            return Err(ArgumentError::Message(
                "A publish token cannot be used with a username or password".to_string(),
            ));
        }
        if self.index.is_some() && (self.publish_url.is_some() || self.check_url.is_some()) {
            return Err(ArgumentError::Message(
                "A publish index cannot be used with a publish URL or check URL".to_string(),
            ));
        }
        self.keyring_provider = value_enum(self.keyring_provider, EnvVars::UV_KEYRING_PROVIDER)?;
        self.no_attestations = self.no_attestations
            || value(None, EnvVars::UV_PUBLISH_NO_ATTESTATIONS)?.unwrap_or(false);
        if !self.no_attestations {
            self.attestations = value_enum(self.attestations, EnvVars::UV_PUBLISH_ATTESTATIONS)?;
        }
        Ok(self)
    }
}

#[cfg(feature = "self-update")]
impl SelfUpdateArgs {
    /// Apply the default GitHub token.
    pub fn with_environment(mut self) -> Result<Self> {
        self.token = value(self.token, EnvVars::UV_GITHUB_TOKEN)?;
        Ok(self)
    }
}
