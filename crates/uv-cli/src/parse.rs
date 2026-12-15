//! Resolve Clap environment defaults that can be overridden by a different argument
//! or by a global argument at another subcommand level.

use std::ffi::{OsStr, OsString};

use clap::error::ErrorKind;
use clap::parser::ValueSource;
use clap::{ArgMatches, Command, CommandFactory, FromArgMatches, Id, Parser};

use uv_static::EnvVars;

use crate::Cli;

/// Clap checks only the argument's own ID when applying an environment default. For a
/// flag pair or a shorthand, another argument can also supply the value.
const ENV_OVERRIDES: &[(&str, &str)] = &[
    (EnvVars::UV_PREVIEW_FEATURES, "preview"),
    (EnvVars::UV_PREVIEW_FEATURES, "no_preview"),
    (EnvVars::UV_SYSTEM_PYTHON, "no_system"),
    (
        EnvVars::UV_BREAK_SYSTEM_PACKAGES,
        "no_break_system_packages",
    ),
    (EnvVars::UV_COMPILE_BYTECODE, "no_compile_bytecode"),
    (EnvVars::UV_REQUIRE_HASHES, "no_require_hashes"),
    (EnvVars::UV_NO_VERIFY_HASHES, "verify_hashes"),
    (EnvVars::UV_NO_BUILD, "build"),
    (EnvVars::UV_NO_BINARY, "binary"),
    (EnvVars::UV_NO_BUILD_ISOLATION, "build_isolation"),
    (EnvVars::UV_PRERELEASE, "pre"),
    (EnvVars::UV_PUBLISH_ATTESTATIONS, "no_attestations"),
];

struct EnvOverride {
    name: OsString,
    id: Id,
}

impl Cli {
    /// Parse the command line before applying environment defaults for overlapping options.
    pub fn try_parse_with_env<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        // Clap applies environment defaults at every level before propagating global
        // arguments. An explicit global option must shadow its default at every level.
        let command = Self::command();
        let globals = command
            .get_arguments()
            .filter(|arg| arg.is_global_set())
            .filter_map(|arg| Some((arg.get_env()?, arg.get_id().clone())));
        let others = ENV_OVERRIDES
            .iter()
            .map(|&(name, id)| (OsStr::new(name), Id::from(id)));
        let mut overrides = globals
            .chain(others)
            .filter(|(name, _)| std::env::var_os(name).is_some())
            .map(|(name, id)| EnvOverride {
                name: name.to_owned(),
                id,
            })
            .collect::<Vec<_>>();
        if overrides.is_empty() {
            return Self::from_arg_matches_mut(&mut command.try_get_matches_from(args)?);
        }

        let args = args.into_iter().map(Into::into).collect::<Vec<_>>();
        overrides.retain(|entry| may_be_explicit(&command, &args, &entry.id));
        if overrides.is_empty() {
            return Self::from_arg_matches_mut(&mut command.try_get_matches_from(args)?);
        }

        let mut matches = match without_env(command, &overrides).try_get_matches_from(&args) {
            Ok(matches) => matches,
            // Render help with all environment annotations, including the current values.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                ) =>
            {
                return Self::try_parse_from(args);
            }
            Err(error) => return Err(error),
        };
        let count = overrides.len();
        overrides.retain(|entry| has_explicit_arg(&matches, &entry.id));
        if overrides.len() != count {
            matches = without_env(Self::command(), &overrides).try_get_matches_from(args)?;
        }
        Self::from_arg_matches_mut(&mut matches)
    }
}

/// Avoid a second parse when the option is absent. A matching token can also be a
/// positional argument or part of an external command, so only Clap can confirm an override.
fn may_be_explicit(command: &Command, args: &[OsString], id: &Id) -> bool {
    command.get_arguments().any(|arg| {
        arg.get_id() == id
            && args.iter().skip(1).any(|value| {
                let value = value.to_string_lossy();
                if let Some(long) = value.strip_prefix("--") {
                    let name = long.split_once('=').map_or(long, |(name, _)| name);
                    arg.get_long() == Some(name)
                        || arg
                            .get_all_aliases()
                            .is_some_and(|aliases| aliases.contains(&name))
                } else {
                    value.strip_prefix('-').is_some_and(|shorts| {
                        arg.get_short().is_some_and(|short| shorts.contains(short))
                            || arg.get_all_short_aliases().is_some_and(|aliases| {
                                aliases.into_iter().any(|alias| shorts.contains(alias))
                            })
                    })
                }
            })
    }) || command
        .get_subcommands()
        .any(|subcommand| may_be_explicit(subcommand, args, id))
}

fn has_explicit_arg(matches: &ArgMatches, id: &Id) -> bool {
    (matches.ids().any(|matched| matched == id)
        && matches.value_source(id.as_str()) == Some(ValueSource::CommandLine))
        || matches
            .subcommand()
            .is_some_and(|(_, subcommand)| has_explicit_arg(subcommand, id))
}

fn without_env(command: Command, overrides: &[EnvOverride]) -> Command {
    command
        .mut_args(|arg| {
            if arg
                .get_env()
                .is_some_and(|env| overrides.iter().any(|entry| env == entry.name))
            {
                arg.env(None)
            } else {
                arg
            }
        })
        .mut_subcommands(|subcommand| without_env(subcommand, overrides))
}
