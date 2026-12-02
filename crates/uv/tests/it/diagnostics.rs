use anyhow::Result;
use assert_fs::prelude::*;

#[test]
fn json_configuration_error_has_safe_source_coordinates() -> Result<()> {
    let context = uv_test::test_context_with_versions!(&[]);
    context.temp_dir.child("uv.toml").write_str(
        "no-index = true\nno-build = 'https://user:secret@example.com/?ticket=value#fragment'",
    )?;

    uv_test::uv_snapshot!(context.filters(), context.command().args([
        "--error-format=json",
        "--color=always",
        "--config-file=uv.toml",
        "--offline",
        "cache",
        "dir",
    ]), @r#"
    exit_code: 2 (failure)
    ----- stderr -----
    {"schema-version":1,"coordinates":{"line-base":1,"column-base":0,"column-encoding":"utf-8"},"level":"error","errors":[{"message":"Failed to parse: uv.toml"},{"message":"invalid type: string \"https://user:******@example.com/?*********************\", expected a boolean","sources":[{"name":"uv.toml","kind":"snippet","windows":[{"line-start":2,"text":"no-build = 'https://user:******@example.com/?*********************'","annotations":[{"kind":"primary","range":{"start":{"line":2,"byte-column":11},"end":{"line":2,"byte-column":67}}}]}]}]}]}
    "#);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn json_resolution_error_keeps_failure_status() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    context
        .temp_dir
        .child("requirements.in")
        .write_str("pypyp==1,>=1.2\n")?;

    uv_test::uv_snapshot!(context.filters(), context.pip_compile()
        .args(["requirements.in", "--offline", "--error-format=json"]), @r#"
    exit_code: 1 (failure)
    ----- stderr -----
    {"schema-version":1,"coordinates":{"line-base":1,"column-base":0,"column-encoding":"utf-8"},"level":"error","errors":[{"message":"No solution found when resolving dependencies"},{"message":"you require pypyp==1 and pypyp>=1.2, which are incompatible"}]}
    "#);

    Ok(())
}

#[test]
fn json_error_format_does_not_change_clap_errors() {
    let context = uv_test::test_context_with_versions!(&[]);
    uv_test::uv_snapshot!(context.filters(), context.command()
        .args(["--error-format=json", "--not-a-real-option"]), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: unexpected argument '--not-a-real-option' found

      tip: a similar argument exists: '--no-managed-python'

    Usage: uv --cache-dir [CACHE_DIR] --no-managed-python <COMMAND>

    For more information, try '--help'.
    ");
}
