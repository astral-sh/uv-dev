//! Install, sync and compile use `PipBuildInputs` to decide which formats are
//! permitted. Check each permission independently, since successful wheel
//! selection says nothing about permission to run a build backend.

use std::error::Error;
use std::slice;

use uv_configuration::PackageNameSpecifier::{All, None as Reset, Package};
use uv_configuration::RequirementsBuildDirective::{NoBinary, OnlyBinary};
use uv_configuration::{
    BuildOptions, PackageNameSpecifier, RequirementsBuildDirective, RequirementsBuildDirectives,
};
use uv_normalize::PackageName;

use super::PipBuildDirectives;
use crate::{BuildEnvironment, Options, PipConfiguration};

#[derive(Clone, Copy, Debug)]
enum Input<'a> {
    CliNoBinary(&'a [PackageNameSpecifier]),
    CliOnlyBinary(&'a [PackageNameSpecifier]),
    CliBuild,
    UvNoBuild(bool),
    Config(&'a str),
    Requirements(&'a [RequirementsBuildDirective]),
}
use Input::{CliBuild, CliNoBinary, CliOnlyBinary, Config, Requirements, UvNoBuild};

#[derive(Debug, PartialEq, Eq)]
enum Format {
    Wheel,
    Source,
}
use Format::{Source, Wheel};

#[test]
fn which_formats_can_resolve() -> Result<(), Box<dyn Error>> {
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
        (&[shared_bans_builds, CliBuild], &[Wheel, Source]),
    ];

    for &(inputs, expected) in cases {
        let options = resolve(inputs)?;
        assert_eq!(permitted(&options, &name), expected, "inputs {inputs:?}");
    }

    // The named exception leaves the build ban in force for other packages.
    let unrelated = "unrelated".parse()?;
    assert_eq!(permitted(&resolve(with_env)?, &unrelated), [Wheel]);
    Ok(())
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

fn resolve(inputs: &[Input<'_>]) -> Result<BuildOptions, Box<dyn Error>> {
    let mut cli = PipBuildDirectives::default();
    let mut env = BuildEnvironment {
        no_binary: Ok(None),
        no_build: Ok(None),
        no_binary_package: None,
        no_build_package: None,
    };
    let mut filesystem = None;
    let mut requirements = RequirementsBuildDirectives::default();
    for &input in inputs {
        match input {
            CliNoBinary(names) => cli.wheels.packages.extend_from_slice(names),
            CliOnlyBinary(names) => cli.builds.packages.extend_from_slice(names),
            CliBuild => cli.builds.all = Some(false),
            UvNoBuild(value) => env.no_build = Ok(Some(value)),
            Config(file) => filesystem = Some(toml::from_str::<Options>(file)?.into()),
            Requirements(directives) => {
                for directive in directives {
                    requirements.apply_line_legacy(directive.clone());
                }
            }
        }
    }
    let config = PipConfiguration::new(filesystem);
    let invocation = config.configured_bans.select(Some(cli), env)?;
    Ok(invocation.resolve(requirements).options)
}
