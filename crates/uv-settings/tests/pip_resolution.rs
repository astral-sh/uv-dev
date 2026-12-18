//! Install, sync and compile use `PipBuildInputs` to decide which formats are
//! permitted. Check each permission independently, since successful wheel
//! selection says nothing about permission to run a build backend.

use std::slice;

use anyhow::Result;

use uv_configuration::PackageNameSpecifier::{All, None as Reset, Package};
use uv_configuration::RequirementsBuildDirective::{NoBinary, OnlyBinary};
use uv_configuration::{
    BuildOptions, PackageNameSpecifier, RequirementsBuildDirective, RequirementsBuildDirectives,
};
use uv_normalize::PackageName;
use uv_settings::{
    EnvironmentOptions, Options, PipBuildEnvironment, PipConfiguration, PipOptions, PipSettings,
};
use uv_static::EnvVars;

#[derive(Clone, Copy, Debug)]
enum Input<'a> {
    CliNoBinary(&'a [PackageNameSpecifier]),
    CliOnlyBinary(&'a [PackageNameSpecifier]),
    CliNoBuild(bool),
    UvNoBuild(bool),
    Config(&'a str),
    Requirements(&'a [RequirementsBuildDirective]),
}
use Input::{CliNoBinary, CliNoBuild, CliOnlyBinary, Config, Requirements, UvNoBuild};

#[derive(Debug, PartialEq, Eq)]
enum Format {
    Wheel,
    Source,
}
use Format::{Source, Wheel};

#[test]
fn which_formats_can_resolve() -> Result<()> {
    let name: PackageName = "basic-package".parse()?;
    let basic = Package(name.clone());
    let named = slice::from_ref(&basic);
    let cli_requires_wheel = CliOnlyBinary(named);
    let requirements_ban_wheel = Requirements(&[NoBinary(basic.clone())]);
    let env_bans_builds = UvNoBuild(true);
    let conflict = &[cli_requires_wheel, requirements_ban_wheel];
    let with_env = &[cli_requires_wheel, requirements_ban_wheel, env_bans_builds];

    let cli_bans_wheel = CliNoBinary(named);
    let cli_reset = CliNoBinary(&[basic.clone(), Reset]);
    let config_bans_wheel = Config(r#"pip.no-binary = ["basic-package"]"#);
    let config_reset = Config(r#"pip.no-binary = ["basic-package", ":none:"]"#);
    let requirements_reset = Requirements(&[NoBinary(basic.clone()), NoBinary(Reset)]);

    let cli_requires_all_wheels = CliOnlyBinary(&[All]);
    let after_wheel_ban_reset =
        Requirements(&[NoBinary(All), NoBinary(Reset), NoBinary(basic.clone())]);
    let after_build_ban_reset = Requirements(&[
        OnlyBinary(All),
        OnlyBinary(Reset),
        OnlyBinary(basic.clone()),
    ]);

    let shared_bans_builds = Config("no-build = true");
    let shared_ban_with_pip_false = Config("no-build = true\npip.no-build = false");
    let pip_ban_with_shared_false = Config("no-build = false\npip.no-build = true");

    let cases: &[(&[Input<'_>], &[Format])] = &[
        (&[], &[Wheel, Source]),
        (&[env_bans_builds], &[Wheel]),
        // With both named bans, neither format is permitted. Adding `UV_NO_BUILD=1`
        // absorbs the CLI's named build ban into a global ban. The named wheel ban
        // then permits a source build for `basic-package`.
        (conflict, &[]),
        (with_env, &[Source]),
        // A reset clears earlier specifiers in a CLI or config list. Requirements
        // interpret each directive independently, so a reset leaves earlier bans in effect.
        (&[cli_bans_wheel], &[Source]),
        (&[cli_reset], &[Wheel, Source]),
        (&[config_bans_wheel], &[Source]),
        (&[config_reset], &[Wheel, Source]),
        (&[requirements_reset], &[Source]),
        (&[cli_requires_all_wheels, after_wheel_ban_reset], &[]),
        (&[cli_bans_wheel, after_build_ban_reset], &[Source]),
        // A false in one namespace does not cancel a ban in the other.
        (&[shared_bans_builds], &[Wheel]),
        (&[shared_ban_with_pip_false], &[Wheel]),
        (&[pip_ban_with_shared_false], &[Wheel]),
        // The environment and CLI can each clear the configured ban.
        (&[shared_bans_builds, UvNoBuild(false)], &[Wheel, Source]),
        (&[shared_bans_builds, CliNoBuild(false)], &[Wheel, Source]),
    ];

    for &(inputs, expected) in cases {
        let options = resolve_build_options(inputs, PipBuildEnvironment::Apply)?;
        assert_eq!(permitted(&options, &name), expected, "inputs {inputs:?}");
    }

    // The named exception leaves the build ban in force for other packages.
    let unrelated = "unrelated".parse()?;
    assert_eq!(
        permitted(
            &resolve_build_options(with_env, PipBuildEnvironment::Apply)?,
            &unrelated
        ),
        [Wheel]
    );
    Ok(())
}

#[test]
fn ignoring_build_environment_still_honors_invocation_bans() -> Result<()> {
    let name = "basic-package".parse()?;
    let options = resolve_build_options(&[UvNoBuild(true)], PipBuildEnvironment::Ignore)?;
    assert_eq!(permitted(&options, &name), [Wheel, Source]);

    let options = resolve_build_options(&[CliNoBuild(true)], PipBuildEnvironment::Ignore)?;
    assert_eq!(permitted(&options, &name), [Wheel]);
    Ok(())
}

#[test]
fn resolve_rejects_late_build_hash_flag() {
    for required in [true, false] {
        let args = PipOptions {
            require_build_hashes: Some(required),
            ..PipOptions::default()
        };
        let error = resolve(args, None, PipBuildEnvironment::Apply, None)
            .expect_err("An explicit build hash flag must go through the earlier policy step");
        assert!(
            error
                .to_string()
                .contains("PipConfiguration::build_hash_checking"),
            "{error}"
        );
    }
}

fn permitted(options: &BuildOptions, name: &PackageName) -> Vec<Format> {
    let mut formats = Vec::new();
    if !options.no_binary_package(name) {
        formats.push(Wheel);
    }
    if !options.no_build_package(name) {
        formats.push(Source);
    }
    formats
}

fn resolve_build_options(
    inputs: &[Input<'_>],
    build_environment: PipBuildEnvironment,
) -> Result<BuildOptions> {
    let mut cli = PipOptions::default();
    let mut uv_no_build = None;
    let mut config = None;
    let mut requirements = RequirementsBuildDirectives::default();
    for &input in inputs {
        match input {
            CliNoBinary(names) => cli
                .no_binary
                .get_or_insert_default()
                .extend_from_slice(names),
            CliOnlyBinary(names) => cli
                .only_binary
                .get_or_insert_default()
                .extend_from_slice(names),
            CliNoBuild(value) => cli.no_build = Some(value),
            UvNoBuild(value) => uv_no_build = Some(value),
            Config(file) => config = Some(file),
            Requirements(directives) => {
                for directive in directives {
                    requirements.apply_line_legacy(directive.clone());
                }
            }
        }
    }
    let settings = resolve(cli, config, build_environment, uv_no_build)?;
    Ok(settings.build_options.resolve(requirements))
}

fn resolve(
    args: PipOptions,
    config: Option<&str>,
    build_environment: PipBuildEnvironment,
    uv_no_build: Option<bool>,
) -> Result<PipSettings> {
    // Hold the environment lock through resolution. Index settings also
    // consult process variables after EnvironmentOptions has been parsed.
    temp_env::with_vars_unset(EnvVars::all_names(), || {
        temp_env::with_var(
            EnvVars::UV_NO_BUILD,
            uv_no_build.map(|value| value.to_string()),
            || {
                let filesystem = config
                    .map(toml::from_str::<Options>)
                    .transpose()?
                    .map(Into::into);
                PipConfiguration::new(filesystem).resolve(
                    args,
                    build_environment,
                    EnvironmentOptions::new()?,
                )
            },
        )
    })
}
