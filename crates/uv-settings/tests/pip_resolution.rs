//! Check each format independently through the public pip resolver. Successful
//! wheel selection says nothing about permission to run a build backend.

use anyhow::Result;
use test_case::test_case;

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

#[derive(Debug, PartialEq, Eq)]
enum Format {
    Wheel,
    Source,
}
use Format::{Source, Wheel};

#[test_case(None, &[Wheel, Source]; "no restrictions")]
#[test_case(Some(true), &[Wheel]; "environment ban alone")]
fn default_permissions(uv_no_build: Option<bool>, expected: &[Format]) -> Result<()> {
    let options = build_options(PipOptions::default(), uv_no_build, None, [])?;
    assert_permitted(&options, &basic(), expected);
    Ok(())
}

// A global build ban absorbs the CLI's named build ban. The named wheel ban
// then becomes an exception that permits builds for this package.
#[test_case(None,       &[],       &[Wheel, Source]; "without UV_NO_BUILD")]
#[test_case(Some(true), &[Source], &[Wheel]; "with UV_NO_BUILD")]
fn conflicting_named_bans(
    uv_no_build: Option<bool>,
    basic_formats: &[Format],
    unrelated_formats: &[Format],
) -> Result<()> {
    let cli = cli_only_binary(Package(basic()));
    let requirements = [NoBinary(Package(basic()))];
    let options = build_options(cli, uv_no_build, None, requirements)?;
    assert_permitted(&options, &basic(), basic_formats);
    assert_permitted(&options, &"unrelated".parse()?, unrelated_formats);
    Ok(())
}

#[test_case(cli_no_binary([Package(basic())]), &[Source]; "named ban")]
#[test_case(cli_no_binary([Package(basic()), Reset]), &[Wheel, Source]; "reset")]
fn cli_reset_clears_earlier_bans(cli: PipOptions, expected: &[Format]) -> Result<()> {
    let options = build_options(cli, None, None, [])?;
    assert_permitted(&options, &basic(), expected);
    Ok(())
}

#[test_case(r#"pip.no-binary = ["basic-package"]"#, &[Source]; "named ban")]
#[test_case(r#"pip.no-binary = ["basic-package", ":none:"]"#, &[Wheel, Source]; "reset")]
fn config_reset_clears_earlier_bans(config: &str, expected: &[Format]) -> Result<()> {
    let options = build_options(PipOptions::default(), None, Some(config), [])?;
    assert_permitted(&options, &basic(), expected);
    Ok(())
}

#[test_case(
    PipOptions::default(),
    [NoBinary(Package(basic())), NoBinary(Reset)],
    &[Source], &[Wheel, Source]; "named wheel ban"
)]
#[test_case(
    cli_only_binary(All),
    [NoBinary(All), NoBinary(Reset), NoBinary(Package(basic()))],
    &[], &[]; "global wheel ban conflicts with CLI global build ban"
)]
#[test_case(
    cli_no_binary([Package(basic())]),
    [OnlyBinary(All), OnlyBinary(Reset), OnlyBinary(Package(basic()))],
    &[Source], &[Wheel]; "global build ban permits CLI named exception"
)]
fn requirements_reset_keeps_earlier_bans(
    cli: PipOptions,
    requirements: impl IntoIterator<Item = RequirementsBuildDirective>,
    basic_formats: &[Format],
    unrelated_formats: &[Format],
) -> Result<()> {
    let options = build_options(cli, None, None, requirements)?;
    assert_permitted(&options, &basic(), basic_formats);
    assert_permitted(&options, &"unrelated".parse()?, unrelated_formats);
    Ok(())
}

#[test_case("no-build = true\npip.no-build = false"; "shared ban")]
#[test_case("no-build = false\npip.no-build = true"; "pip ban")]
fn either_namespace_can_ban_builds(config: &str) -> Result<()> {
    let options = build_options(PipOptions::default(), None, Some(config), [])?;
    assert_permitted(&options, &basic(), &[Wheel]);
    Ok(())
}

#[test_case(None,        None,        &[Wheel]; "config alone")]
#[test_case(None,        Some(false), &[Wheel, Source]; "environment clears ban")]
#[test_case(Some(false), None,        &[Wheel, Source]; "CLI clears ban")]
#[test_case(Some(false), Some(true),  &[Wheel, Source]; "CLI clears environment ban")]
fn configured_build_ban(
    no_build: Option<bool>,
    uv_no_build: Option<bool>,
    expected: &[Format],
) -> Result<()> {
    let cli = PipOptions {
        no_build,
        ..PipOptions::default()
    };
    let options = build_options(cli, uv_no_build, Some("no-build = true"), [])?;
    assert_permitted(&options, &basic(), expected);
    Ok(())
}

#[test_case(None, Some(true), &[Wheel, Source]; "ignores environment ban")]
#[test_case(Some(true), None, &[Wheel]; "honors explicit ban")]
fn ignoring_build_environment(
    no_build: Option<bool>,
    uv_no_build: Option<bool>,
    expected: &[Format],
) -> Result<()> {
    let cli = PipOptions {
        no_build,
        ..PipOptions::default()
    };
    let settings = resolve(cli, uv_no_build, None, PipBuildEnvironment::Ignore)?;
    let options = settings
        .build_options
        .resolve(RequirementsBuildDirectives::default());
    assert_permitted(&options, &basic(), expected);
    Ok(())
}

#[test_case(true)]
#[test_case(false)]
fn resolve_rejects_late_build_hash_flag(required: bool) {
    let args = PipOptions {
        require_build_hashes: Some(required),
        ..PipOptions::default()
    };
    let error = resolve(args, None, None, PipBuildEnvironment::Apply)
        .expect_err("An explicit build hash flag must go through the earlier policy step");
    assert!(
        error
            .to_string()
            .contains("PipConfiguration::build_hash_checking"),
        "{error}"
    );
}

fn basic() -> PackageName {
    "basic-package".parse().expect("valid package name")
}

fn cli_no_binary(packages: impl Into<Vec<PackageNameSpecifier>>) -> PipOptions {
    PipOptions {
        no_binary: Some(packages.into()),
        ..PipOptions::default()
    }
}

fn cli_only_binary(package: PackageNameSpecifier) -> PipOptions {
    PipOptions {
        only_binary: Some(vec![package]),
        ..PipOptions::default()
    }
}

#[track_caller]
fn assert_permitted(options: &BuildOptions, name: &PackageName, expected: &[Format]) {
    let wheel = !options.no_binary_package(name);
    let source = !options.no_build_package(name);
    assert_eq!(wheel, expected.contains(&Wheel), "wheel for {name}");
    assert_eq!(
        source,
        expected.contains(&Source),
        "source build for {name}"
    );
}

fn build_options(
    cli: PipOptions,
    uv_no_build: Option<bool>,
    config: Option<&str>,
    lines: impl IntoIterator<Item = RequirementsBuildDirective>,
) -> Result<BuildOptions> {
    let settings = resolve(cli, uv_no_build, config, PipBuildEnvironment::Apply)?;
    let mut requirements = RequirementsBuildDirectives::default();
    for line in lines {
        requirements.apply_line_legacy(line);
    }
    Ok(settings.build_options.resolve(requirements))
}

fn resolve(
    args: PipOptions,
    uv_no_build: Option<bool>,
    config: Option<&str>,
    build_environment: PipBuildEnvironment,
) -> Result<PipSettings> {
    let filesystem = config
        .map(toml::from_str::<Options>)
        .transpose()?
        .map(Into::into);
    let configuration = PipConfiguration::new(filesystem);
    let value = uv_no_build.map(|value| value.to_string());
    // Hold the environment lock through resolution. Index settings also
    // consult process variables after EnvironmentOptions has been parsed.
    temp_env::with_vars_unset(EnvVars::all_names(), || {
        temp_env::with_var(EnvVars::UV_NO_BUILD, value, || {
            configuration.resolve(args, build_environment, EnvironmentOptions::new()?)
        })
    })
}
