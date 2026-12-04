#[cfg(feature = "test-python")]
use anyhow::Context;
use anyhow::Result;
use assert_fs::prelude::*;
#[cfg(feature = "test-python")]
use serde_json::Value;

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
        .write_str("pypyp==1,>=1.2")?;

    uv_test::uv_snapshot!(context.filters(), context.pip_compile()
        .args(["requirements.in", "--offline", "--error-format=json"]), @r#"
    exit_code: 1 (failure)
    ----- stderr -----
    {"schema-version":1,"coordinates":{"line-base":1,"column-base":0,"column-encoding":"utf-8"},"level":"error","errors":[{"message":"No solution found when resolving dependencies"},{"message":"you require pypyp==1 and pypyp>=1.2, which are incompatible","sources":[{"name":"requirements.in","kind":"snippet","windows":[{"line-start":1,"text":"pypyp==1,>=1.2","annotations":[{"kind":"primary","range":{"start":{"line":1,"byte-column":0},"end":{"line":1,"byte-column":14}},"label":"no version can satisfy this requirement"}]}]}]}]}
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

#[test]
#[cfg(feature = "test-python")]
fn json_source_marker_suggestion_identifies_a_usable_edit() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let source = "# café\n[project]\nname = 'project'\nversion = '0.1.0'\nrequires-python = '>=3.12'\n[tool.uv.sources]\ndemo = [\n  { url = \"https\\u003a//user:sentinel-secret@example.com/one.whl?private=sentinel-secret\", marker = \"sys_platform == 'linux'\" },\n  { url = 'https://user:sentinel-secret@example.com/two.whl#sentinel-secret', marker = \"python_version >= '3.12'\" },\n]\n";
    let pyproject = context.temp_dir.child("pyproject.toml");
    pyproject.write_str(source)?;

    // The standard path filters rewrite the JSON escapes in the annotated source.
    let filters: &[(&str, &str)] = &[];
    let output = uv_test::uv_snapshot!(filters,
        context.lock().args(["--offline", "--error-format=json"]), @r#"
    exit_code: 2 (failure)
    ----- stderr -----
    {"schema-version":1,"coordinates":{"line-base":1,"column-base":0,"column-encoding":"utf-8"},"level":"error","errors":[{"message":"Overlapping source markers for `demo`","sources":[{"name":"pyproject.toml","kind":"snippet","windows":[{"line-start":9,"text":"  { url = 'https://user:***************@example.com/two.whl#***************', marker = \"python_version >= '3.12'\" },\n","annotations":[{"kind":"primary","range":{"start":{"line":9,"byte-column":87},"end":{"line":9,"byte-column":113}},"label":"overlapping marker"}]}]},{"name":"pyproject.toml","kind":"location","position":{"line":8,"byte-column":100}}],"hints":[{"message":"restrict this marker to `python_full_version >= '3.12' and sys_platform != 'linux'`","ordering":"any","suggestion":{"applicability":"display-only","source":{"name":"pyproject.toml","kind":"location","position":{"line":9,"byte-column":87}},"edits":[{"range":{"start":{"line":9,"byte-column":87},"end":{"line":9,"byte-column":113}},"replacement":"\"python_full_version >= '3.12' and sys_platform != 'linux'\""}]}}]}]}
    "#);
    let report: Value = serde_json::from_slice(&output.stderr)?;
    let suggestion = report["errors"]
        .as_array()
        .context("error chain is an array")?
        .iter()
        .flat_map(|error| error["hints"].as_array().into_iter().flatten())
        .find_map(|hint| hint.get("suggestion"))
        .context("the marker conflict has an exact edit")?;
    assert_eq!(suggestion["applicability"], "display-only");
    assert_eq!(suggestion["source"]["kind"], "location");
    let edits = suggestion["edits"]
        .as_array()
        .context("edits are an array")?;
    let [edit] = edits.as_slice() else {
        anyhow::bail!("expected one marker edit");
    };
    let offset = |position: &Value| -> Result<usize> {
        let line = usize::try_from(position["line"].as_u64().context("one-based line")?)?;
        let column = usize::try_from(
            position["byte-column"]
                .as_u64()
                .context("zero-based UTF-8 byte column")?,
        )?;
        Ok(source
            .split_inclusive('\n')
            .take(line.checked_sub(1).context("line must be positive")?)
            .map(str::len)
            .sum::<usize>()
            + column)
    };
    let start = offset(&edit["range"]["start"])?;
    let end = offset(&edit["range"]["end"])?;
    let replacement = edit["replacement"]
        .as_str()
        .context("replacement is a string")?;
    let mut updated = source.to_string();
    updated.replace_range(start..end, replacement);
    pyproject.write_str(&updated)?;
    let output = context.lock().arg("--offline").output()?;
    assert_eq!(output.status.code(), Some(0));
    Ok(())
}
