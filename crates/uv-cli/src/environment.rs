//! Resolve environment defaults after parsing command-line arguments.

use std::ffi::OsStr;
use std::fmt::Display;
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::bail;
use clap::ValueEnum;
use clap_lex::OsStrExt;
use uv_static::{
    EnvVars, InvalidEnvironmentVariable, parse_boolish_environment_variable,
    parse_environment_path, parse_environment_value, path_from_env,
};

#[cfg(feature = "self-update")]
use crate::SelfUpdateArgs;
use crate::options::{self, ArgumentError};
use crate::{
    Cli, Commands, HashCheckingArgs, IndexArgs, Maybe, PublishArgs, TopLevelArgs,
    parse_default_index, parse_extra_index_url, parse_find_links, parse_index_url, parse_indices,
    parse_insecure_host,
};

type Result<T, E = InvalidEnvironmentVariable> = std::result::Result<T, E>;

fn resolve<T, E: Display>(
    cli: Option<T>,
    name: &'static str,
    parse: impl FnOnce(&str) -> Result<T, E>,
) -> Result<Option<T>> {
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
) -> Result<T> {
    // Like clap, reject non-Unicode arguments without printing their raw bytes.
    if value.to_str().is_none() {
        return Err(InvalidEnvironmentVariable {
            name: name.to_string(),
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
) -> Result<Option<Vec<T>>> {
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
    resolve(cli, name, str::parse)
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
}

pub(crate) fn path(cli: Option<PathBuf>, name: &'static str) -> Result<Option<PathBuf>> {
    match cli {
        Some(value) => Ok(Some(value)),
        None => path_from_env(name),
    }
}

pub(crate) fn flag(cli: bool, name: &'static str) -> Result<bool> {
    Ok(cli || parse_boolish_environment_variable(name)?.unwrap_or_default())
}

/// Reject an explicit flag if a conflicting flag is set in the environment.
pub(crate) fn check_conflict(flag: &str, name: &'static str) -> anyhow::Result<()> {
    // Clap rejects `UV_NO_SOURCES=false uv sync --frozen` because it treats `--no-sources`
    // as present even when its value is false. For compatibility, we check for presence
    // here too. In the future, we may only report conflicts when the flag is enabled.
    if parse_boolish_environment_variable(name)?.is_some() {
        bail!(ArgumentError(format!(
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
    opposite: &str,
) -> anyhow::Result<Option<bool>> {
    if let Some(value) = options::flag(yes, no, name)? {
        if !value {
            check_conflict(opposite, variable)?;
        }
        return Ok(Some(value));
    }
    Ok(parse_boolish_environment_variable(variable)?.filter(|value| *value))
}

pub(crate) fn break_system_packages(allow: bool, disallow: bool) -> anyhow::Result<Option<bool>> {
    flag_with_env(
        allow,
        disallow,
        "break-system-packages",
        EnvVars::UV_BREAK_SYSTEM_PACKAGES,
        "no-break-system-packages",
    )
}

pub(crate) fn compile_bytecode(compile: bool, no_compile: bool) -> anyhow::Result<Option<bool>> {
    flag_with_env(
        compile,
        no_compile,
        "compile-bytecode",
        EnvVars::UV_COMPILE_BYTECODE,
        "no-compile-bytecode",
    )
}

impl HashCheckingArgs {
    pub(crate) fn require_hashes(&self) -> anyhow::Result<Option<bool>> {
        flag_with_env(
            self.require_hashes,
            self.no_require_hashes,
            "require-hashes",
            EnvVars::UV_REQUIRE_HASHES,
            "no-require-hashes",
        )
    }

    pub(crate) fn verify_hashes(&self) -> anyhow::Result<Option<bool>> {
        let disabled = flag_with_env(
            self.no_verify_hashes,
            self.verify_hashes,
            "verify-hashes",
            EnvVars::UV_NO_VERIFY_HASHES,
            "verify-hashes",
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

impl Cli {
    /// Apply defaults needed before switching directories or looking for configuration files.
    pub fn resolve_environment(&mut self) -> Result<()> {
        self.top_level.resolve_environment()?;

        // Parsing an index URL makes relative paths absolute. Parse `UV_PUBLISH_CHECK_URL`
        // alongside `--check-url` so both start from the invocation directory, even with
        // `--directory`. Changing that base can change which uploads uv skips.
        if let Commands::Publish(args) = self.command.as_mut() {
            args.check_url = value(args.check_url.take(), EnvVars::UV_PUBLISH_CHECK_URL)?;
        }
        Ok(())
    }
}

impl TopLevelArgs {
    fn resolve_environment(&mut self) -> Result<()> {
        self.no_config |=
            parse_boolish_environment_variable(EnvVars::UV_NO_CONFIG)?.unwrap_or_default();
        self.config_file = self
            .config_file
            .take()
            .or(path_from_env(EnvVars::UV_CONFIG_FILE)?);
        let args = &mut self.global_args;
        args.directory = args
            .directory
            .take()
            .or(path_from_env(EnvVars::UV_WORKING_DIR)?);
        args.project = args.project.take().or(path_from_env(EnvVars::UV_PROJECT)?);
        args.variants_target = args
            .variants_target
            .take()
            .or(path_from_env(EnvVars::UV_VARIANTS_TARGET)?);
        args.python_preference = args
            .python_preference
            .or(value_enum(None, EnvVars::UV_PYTHON_PREFERENCE)?);
        args.allow_insecure_host = args.allow_insecure_host.take().or(delimited(
            None,
            EnvVars::UV_INSECURE_HOST,
            " ",
            parse_insecure_host,
        )?);
        let preview_features = delimited(None, EnvVars::UV_PREVIEW_FEATURES, ",", str::parse)?;
        if args.preview_features.is_empty() {
            args.preview_features = preview_features.unwrap_or_default();
        }
        Ok(())
    }
}

pub(crate) fn env_files(cli: Vec<String>) -> Result<Vec<String>> {
    if !cli.is_empty() {
        return Ok(cli);
    }
    Ok(value(None, EnvVars::UV_ENV_FILE)?.into_iter().collect())
}

pub(crate) fn tool_env_files(cli: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !cli.is_empty() {
        return Ok(cli);
    }
    let Some(value) = std::env::var_os(EnvVars::UV_ENV_FILE) else {
        return Ok(cli);
    };
    value
        .split(" ")
        .map(|path| parse_environment_path(EnvVars::UV_ENV_FILE, path))
        .collect()
}

impl IndexArgs {
    pub(crate) fn with_environment(mut self) -> Result<Self> {
        self.index = resolve(self.index, EnvVars::UV_INDEX, |value| {
            parse_indices(value).map(|indices| vec![indices])
        })?;
        self.default_index = resolve(
            self.default_index,
            EnvVars::UV_DEFAULT_INDEX,
            parse_default_index,
        )?;
        self.index_url = resolve(self.index_url, EnvVars::UV_INDEX_URL, parse_index_url)?;
        self.extra_index_url = delimited(
            self.extra_index_url,
            EnvVars::UV_EXTRA_INDEX_URL,
            " ",
            parse_extra_index_url,
        )?;
        self.find_links = delimited(
            self.find_links,
            EnvVars::UV_FIND_LINKS,
            ",",
            parse_find_links,
        )?;
        Ok(self)
    }
}

impl PublishArgs {
    pub(crate) fn with_environment(mut self) -> anyhow::Result<Self> {
        self.token = value(self.token, EnvVars::UV_PUBLISH_TOKEN)?;
        self.username = value(self.username, EnvVars::UV_PUBLISH_USERNAME)?;
        self.password = value(self.password, EnvVars::UV_PUBLISH_PASSWORD)?;
        self.index = value(self.index, EnvVars::UV_PUBLISH_INDEX)?;
        self.publish_url = value(self.publish_url, EnvVars::UV_PUBLISH_URL)?;
        // Different credential types and upload destinations are mutually exclusive across
        // all sources. Silently dropping one could send credentials to an unintended host.
        if self.token.is_some() && (self.username.is_some() || self.password.is_some()) {
            bail!(ArgumentError(
                "A publish token cannot be used with a username or password".to_string(),
            ));
        }
        if self.index.is_some() && (self.publish_url.is_some() || self.check_url.is_some()) {
            bail!(ArgumentError(
                "A publish index cannot be used with a publish URL or check URL".to_string(),
            ));
        }
        self.keyring_provider = value_enum(self.keyring_provider, EnvVars::UV_KEYRING_PROVIDER)?;
        self.no_attestations = self.no_attestations
            || value(None, EnvVars::UV_PUBLISH_NO_ATTESTATIONS)?.unwrap_or(false);
        self.attestations = value_enum(self.attestations, EnvVars::UV_PUBLISH_ATTESTATIONS)?;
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
