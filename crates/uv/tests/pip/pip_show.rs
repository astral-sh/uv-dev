use anyhow::Result;
use assert_cmd::prelude::*;
#[cfg(feature = "test-python")]
use assert_fs::fixture::ChildPath;
use assert_fs::fixture::FileWriteStr;
use assert_fs::fixture::PathChild;
use indoc::indoc;

use uv_static::EnvVars;

#[cfg(feature = "test-pypi")]
use uv_test::copy_dir_ignore;
use uv_test::uv_snapshot;

#[test]
#[cfg(all(unix, feature = "test-python"))]
fn show_unreadable_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata = context
        .site_packages()
        .join("project-1.0.dist-info/METADATA");
    fs_err::create_dir_all(metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("project"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: failed to read from file `[SITE_PACKAGES]/project-1.0.dist-info/METADATA`: Is a directory (os error 21)
    ");
    Ok(())
}

/// A second installation with the same name can also contribute to `Required-by`.
#[test]
#[cfg(all(unix, feature = "test-python"))]
fn show_unreadable_consumer_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let packages = ChildPath::new(context.site_packages());
    packages
        .child("project-1.0.dist-info/METADATA")
        .write_str("Metadata-Version: 2.1\nName: project\nVersion: 1.0\n")?;
    packages
        .child("consumer-1.0.dist-info/METADATA")
        .write_str(
            "Metadata-Version: 2.1\nName: consumer\nVersion: 1.0\nRequires-Dist: project\n",
        )?;
    fs_err::create_dir_all(packages.child("consumer-2.0.dist-info/METADATA"))?;

    uv_snapshot!(context.filters(), context.pip_show().arg("project"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: failed to read from file `[SITE_PACKAGES]/consumer-2.0.dist-info/METADATA`: Is a directory (os error 21)
    ");
    Ok(())
}

/// Each version has its own requirements. A consumer of either version contributes once.
#[test]
#[cfg(feature = "test-python")]
fn show_duplicate_installed_names() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let packages = ChildPath::new(context.site_packages());
    packages
        .child("consumer-1.dist-info/METADATA")
        .write_str(indoc! {"
        Metadata-Version: 2.1
        Name: consumer
        Version: 1
        Requires-Dist: first-pkg
        Requires-Dist: consumer
    "})?;
    packages
        .child("consumer-2.dist-info/METADATA")
        .write_str(indoc! {"
        Metadata-Version: 2.1
        Name: consumer
        Version: 2
        Requires-Dist: second
        Requires-Dist: first-pkg; python_version < '2'
    "})?;
    packages
        .child("another-1.dist-info/METADATA")
        .write_str(indoc! {"
        Metadata-Version: 2.1
        Name: another
        Version: 1
        Requires-Dist: First.Pkg
        Requires-Dist: first_pkg
    "})?;
    packages
        .child("first_pkg-1.dist-info/METADATA")
        .write_str(indoc! {"
        Metadata-Version: 2.1
        Name: first_pkg
        Version: 1
    "})?;
    packages
        .child("second-1.dist-info/METADATA")
        .write_str(indoc! {"
        Metadata-Version: 2.1
        Name: second
        Version: 1
        Requires-Dist: ???
    "})?;

    uv_snapshot!(context.filters(), context.pip_show().args(["second", "consumer", "First.Pkg"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: consumer
    Version: 1
    Location: [SITE_PACKAGES]/
    Requires: consumer, first-pkg
    Required-by:
    ---
    Name: consumer
    Version: 2
    Location: [SITE_PACKAGES]/
    Requires: second
    Required-by:
    ---
    Name: first-pkg
    Version: 1
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by: another, consumer
    ---
    Name: second
    Version: 1
    Location: [SITE_PACKAGES]/
    Required-by: consumer
    ");
    Ok(())
}

#[test]
fn show_empty() {
    let context = uv_test::test_context!("3.12");

    uv_snapshot!(context.pip_show(), @"
    exit_code: 1 (failure)
    ----- stderr -----
    warning: Please provide a package name or names.
    "
    );
}

#[test]
#[cfg(feature = "test-python")]
fn show_lenient_requirement_warning_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let directory = context
        .site_packages()
        .join("metadata_warning-1.0.0.dist-info");
    fs_err::create_dir(&directory)?;
    let metadata_path = directory.join("METADATA");
    let metadata = indoc! {"
        Metadata-Version: 2.3
        Name: metadata-warning
        Version: 1.0.0
        Requires-Dist: dependency @ 'https://user:requires-secret@example.com/private-1.0-py3-none-any.whl?sig=signature-secret'
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("metadata-warning").env(EnvVars::RUST_LOG, "warn"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: metadata-warning
    Version: 1.0.0
    Location: [SITE_PACKAGES]/
    Requires: dependency
    Required-by:

    ----- stderr -----
    WARN Fixing invalid requirement by removing stray quotes
    ");
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_invalid_extra_warning_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let directory = context
        .site_packages()
        .join("metadata_warning-1.0.0.dist-info");
    fs_err::create_dir(&directory)?;
    let metadata_path = directory.join("METADATA");
    let metadata = indoc! {"
        Metadata-Version: 2.3
        Name: metadata-warning
        Version: 1.0.0
        Provides-Extra: https://user:extra-secret@example.com/private.whl?sig=signature-secret
        Provides-Extra: valid
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("metadata-warning").env(EnvVars::RUST_LOG, "warn"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: metadata-warning
    Version: 1.0.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:

    ----- stderr -----
    WARN Ignoring invalid extra in metadata for `metadata-warning`
    ");
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_invalid_legacy_file_name_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata_path = context.site_packages().join("legacy_warning.egg-info");
    let metadata = indoc! {"
        Metadata-Version: 1.1
        Name: https://user:legacy-secret@example.com/private.whl?sig=signature-secret
        Version: 1.0.0
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("legacy-warning").env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stderr -----
    WARN Failed to parse metadata at `[SITE_PACKAGES]/legacy_warning.egg-info`: invalid `Name` field
    warning: Package(s) not found for: legacy-warning
    "#);
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_invalid_legacy_directory_name_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let directory = context.site_packages().join("legacy_warning.egg-info");
    fs_err::create_dir(&directory)?;
    let metadata_path = directory.join("PKG-INFO");
    let metadata = indoc! {"
        Metadata-Version: 1.1
        Name: https://user:legacy-secret@example.com/private.whl?sig=signature-secret
        Version: 1.0.0
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("legacy-warning").env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stderr -----
    WARN Failed to parse metadata at `[SITE_PACKAGES]/legacy_warning.egg-info/PKG-INFO`: invalid `Name` field
    warning: Package(s) not found for: legacy-warning
    "#);
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_invalid_legacy_editable_name_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let source = context.temp_dir.join("legacy-source");
    let directory = source.join("legacy_warning.egg-info");
    fs_err::create_dir_all(&directory)?;
    fs_err::write(
        context.site_packages().join("legacy-warning.egg-link"),
        format!("{}\n", source.display()),
    )?;
    let metadata_path = directory.join("PKG-INFO");
    let metadata = indoc! {"
        Metadata-Version: 1.1
        Name: https://user:legacy-secret@example.com/private.whl?sig=signature-secret
        Version: 1.0.0
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("legacy-warning").env(EnvVars::RUST_LOG, "warn"), @r#"
    exit_code: 1 (failure)
    ----- stderr -----
    WARN Failed to parse metadata at `legacy-source/legacy_warning.egg-info/PKG-INFO`: invalid `Name` field
    warning: Package(s) not found for: legacy-warning
    "#);
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_invalid_legacy_file_version_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata_path = context.site_packages().join("legacy_warning.egg-info");
    let metadata = indoc! {"
        Metadata-Version: 1.1
        Name: legacy-warning
        Version: 0.1-https://user:legacy-secret@example.com/private.whl?sig=signature-secret
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("legacy-warning").env(EnvVars::RUST_LOG, "warn"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to read metadata from: [SITE_PACKAGES]/legacy_warning.egg-info
      cause: Invalid `Version` field in installed metadata: `[SITE_PACKAGES]/legacy_warning.egg-info`
    ");
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_invalid_legacy_directory_version_omits_source() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let directory = context.site_packages().join("legacy_warning.egg-info");
    fs_err::create_dir(&directory)?;
    let metadata_path = directory.join("PKG-INFO");
    let metadata = indoc! {"
        Metadata-Version: 1.1
        Name: legacy-warning
        Version: 0.1-https://user:legacy-secret@example.com/private.whl?sig=signature-secret
    "};
    fs_err::write(&metadata_path, metadata)?;

    uv_snapshot!(context.filters(), context.pip_show().arg("legacy-warning").env(EnvVars::RUST_LOG, "warn"), @"
    exit_code: 2 (failure)
    ----- stderr -----
    error: Failed to read metadata from: [SITE_PACKAGES]/legacy_warning.egg-info
      cause: Invalid `Version` field in installed metadata: `[SITE_PACKAGES]/legacy_warning.egg-info/PKG-INFO`
    ");
    assert_eq!(fs_err::read_to_string(metadata_path)?, metadata);
    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_requires_multiple() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str("requests==2.31.0")?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 5 packages in [TIME]
    Prepared 5 packages in [TIME]
    Installed 5 packages in [TIME]
     + certifi==2024.2.2
     + charset-normalizer==3.3.2
     + idna==3.6
     + requests==2.31.0
     + urllib3==2.2.1
    "
    );

    context.assert_command("import requests").success();
    uv_snapshot!(context.filters(), context.pip_show()
        .arg("requests"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: requests
    Version: 2.31.0
    Summary: Python HTTP for Humans.
    Home-page: https://requests.readthedocs.io/
    Author: Kenneth Reitz
    Author-email: me@kennethreitz.org
    License: Apache 2.0
    Location: [SITE_PACKAGES]/
    Requires: certifi, charset-normalizer, idna, urllib3
    Required-by:
    "
    );

    Ok(())
}

/// Asserts that the Python version marker in the metadata is correctly evaluated.
/// `click` v8.1.7 requires `importlib-metadata`, but only when `python_version < "3.8"`.
#[test]
#[cfg(feature = "test-pypi")]
fn show_python_version_marker() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str("click==8.1.7")?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 1 package in [TIME]
    Prepared 1 package in [TIME]
    Installed 1 package in [TIME]
     + click==8.1.7
    "
    );

    context.assert_command("import click").success();

    let mut filters = context.filters();
    if cfg!(windows) {
        filters.push(("Requires: colorama", "Requires:"));
    }

    uv_snapshot!(filters, context.pip_show()
        .arg("click"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: click
    Version: 8.1.7
    Summary: Composable command line interface toolkit
    Home-page: https://palletsprojects.com/p/click/
    License: BSD-3-Clause
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_found_single_package() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str("MarkupSafe==2.1.3")?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 1 package in [TIME]
    Prepared 1 package in [TIME]
    Installed 1 package in [TIME]
     + markupsafe==2.1.3
    "
    );

    context.assert_command("import markupsafe").success();

    uv_snapshot!(context.filters(), context.pip_show()
        .arg("markupsafe"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: markupsafe
    Version: 2.1.3
    Summary: Safely add untrusted strings to HTML/XML markup.
    License: BSD-3-Clause
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_found_multiple_packages() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str(indoc! {r"
        MarkupSafe==2.1.3
        pip==21.3.1
    "
    })?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 2 packages in [TIME]
    Prepared 2 packages in [TIME]
    Installed 2 packages in [TIME]
     + markupsafe==2.1.3
     + pip==21.3.1
    "
    );

    context.assert_command("import markupsafe").success();

    uv_snapshot!(context.filters(), context.pip_show()
        .arg("markupsafe")
        .arg("pip"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: markupsafe
    Version: 2.1.3
    Summary: Safely add untrusted strings to HTML/XML markup.
    License: BSD-3-Clause
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    ---
    Name: pip
    Version: 21.3.1
    Summary: The PyPA recommended tool for installing Python packages.
    Home-page: https://pip.pypa.io/
    Author: The pip developers
    Author-email: distutils-sig@python.org
    License: MIT
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_found_one_out_of_three() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str(indoc! {r"
        MarkupSafe==2.1.3
        pip==21.3.1
    "
    })?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 2 packages in [TIME]
    Prepared 2 packages in [TIME]
    Installed 2 packages in [TIME]
     + markupsafe==2.1.3
     + pip==21.3.1
    "
    );

    context.assert_command("import markupsafe").success();

    uv_snapshot!(context.filters(), context.pip_show()
        .arg("markupsafe")
        .arg("flask")
        .arg("django"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: markupsafe
    Version: 2.1.3
    Summary: Safely add untrusted strings to HTML/XML markup.
    License: BSD-3-Clause
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:

    ----- stderr -----
    warning: Package(s) not found for: django, flask
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_found_one_out_of_two_quiet() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str(indoc! {r"
        MarkupSafe==2.1.3
        pip==21.3.1
    "
    })?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 2 packages in [TIME]
    Prepared 2 packages in [TIME]
    Installed 2 packages in [TIME]
     + markupsafe==2.1.3
     + pip==21.3.1
    "
    );

    context.assert_command("import markupsafe").success();

    // Flask isn't installed, but markupsafe is, so the command should succeed.
    uv_snapshot!(context.pip_show()
        .arg("markupsafe")
        .arg("flask")
        .arg("--quiet"), @"
    exit_code: 0 (success)
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_empty_quiet() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str(indoc! {r"
        MarkupSafe==2.1.3
        pip==21.3.1
    "
    })?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 2 packages in [TIME]
    Prepared 2 packages in [TIME]
    Installed 2 packages in [TIME]
     + markupsafe==2.1.3
     + pip==21.3.1
    "
    );

    context.assert_command("import markupsafe").success();

    // Flask isn't installed, so the command should fail.
    uv_snapshot!(context.pip_show()
        .arg("flask")
        .arg("--quiet"), @"
    exit_code: 1 (failure)
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_editable() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    copy_dir_ignore(
        context.workspace_root.join("test/packages/poetry_editable"),
        context.temp_dir.child("poetry_editable"),
    )?;

    // Install the editable package.
    context
        .pip_install()
        .arg("-e")
        .arg("poetry_editable")
        .env(EnvVars::CARGO_TARGET_DIR, context.temp_dir.join("target"))
        .assert()
        .success();

    uv_snapshot!(context.filters(), context.pip_show()
        .arg("poetry-editable"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: poetry-editable
    Version: 0.1.0
    Author: Astral Software Inc.
    Author-email: hey@astral.sh
    Location: [SITE_PACKAGES]/
    Editable project location: [TEMP_DIR]/poetry_editable
    Requires: anyio
    Required-by:
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_required_by_multiple() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str(indoc! {r"
        anyio==4.0.0
        requests==2.31.0
    "
    })?;

    uv_snapshot!(context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 7 packages in [TIME]
    Prepared 7 packages in [TIME]
    Installed 7 packages in [TIME]
     + anyio==4.0.0
     + certifi==2024.2.2
     + charset-normalizer==3.3.2
     + idna==3.6
     + requests==2.31.0
     + sniffio==1.3.1
     + urllib3==2.2.1
    "
    );

    context.assert_command("import requests").success();

    // idna is required by anyio and requests
    uv_snapshot!(context.filters(), context.pip_show()
        .arg("idna"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: idna
    Version: 3.6
    Summary: Internationalized Domain Names in Applications (IDNA)
    Author-email: Kim Davies <kim+pypi@gumleaf.org>
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by: anyio, requests
    "
    );

    Ok(())
}

/// Installed `RECORD` entries can give the absolute path to files outside site-packages.
#[test]
#[cfg(feature = "test-python")]
fn show_files_absolute_record_path() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let directory = context.site_packages().join("example-1.0.dist-info");
    fs_err::create_dir(&directory)?;
    fs_err::write(
        directory.join("METADATA"),
        "Metadata-Version: 2.1\nName: example\nVersion: 1.0\n",
    )?;
    fs_err::write(
        directory.join("RECORD"),
        "example.py,,\n/opt/bin/example,,\n",
    )?;

    uv_snapshot!(context.filters(), context.pip_show().args(["--files", "example"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: example
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
      example.py
      /opt/bin/example
    ");
    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_files() {
    let context = uv_test::test_context!("3.12");

    uv_snapshot!(context
        .pip_install()
        .arg("requests==2.31.0")
        .arg("--strict"), @"
    exit_code: 0 (success)
    ----- stderr -----
    Resolved 5 packages in [TIME]
    Prepared 5 packages in [TIME]
    Installed 5 packages in [TIME]
     + certifi==2024.2.2
     + charset-normalizer==3.3.2
     + idna==3.6
     + requests==2.31.0
     + urllib3==2.2.1
    "
    );

    // Windows has a different files order.
    #[cfg(not(windows))]
    uv_snapshot!(context.filters(), context.pip_show().arg("requests").arg("--files"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: requests
    Version: 2.31.0
    Summary: Python HTTP for Humans.
    Home-page: https://requests.readthedocs.io/
    Author: Kenneth Reitz
    Author-email: me@kennethreitz.org
    License: Apache 2.0
    Location: [SITE_PACKAGES]/
    Requires: certifi, charset-normalizer, idna, urllib3
    Required-by:
    Files:
      requests-2.31.0.dist-info/INSTALLER
      requests-2.31.0.dist-info/LICENSE
      requests-2.31.0.dist-info/METADATA
      requests-2.31.0.dist-info/RECORD
      requests-2.31.0.dist-info/REQUESTED
      requests-2.31.0.dist-info/WHEEL
      requests-2.31.0.dist-info/top_level.txt
      requests/__init__.py
      requests/__version__.py
      requests/_internal_utils.py
      requests/adapters.py
      requests/api.py
      requests/auth.py
      requests/certs.py
      requests/compat.py
      requests/cookies.py
      requests/exceptions.py
      requests/help.py
      requests/hooks.py
      requests/models.py
      requests/packages.py
      requests/sessions.py
      requests/status_codes.py
      requests/structures.py
      requests/utils.py
    ");
}

/// An installation without a file list still has metadata, and other packages can have a list.
#[test]
#[cfg(feature = "test-python")]
fn show_files_without_record() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let packages = ChildPath::new(context.site_packages());
    packages
        .child("first-1.0.dist-info/METADATA")
        .write_str("Metadata-Version: 2.1\nName: first\nVersion: 1.0\n")?;
    let last = packages.child("last-1.0.dist-info");
    last.child("METADATA")
        .write_str("Metadata-Version: 2.1\nName: last\nVersion: 1.0\n")?;
    last.child("RECORD").write_str("last.py,,\n")?;
    last.child("installed-files.txt")
        .write_str("../obsolete.py\n")?;

    uv_snapshot!(context.filters(), context.pip_show().args(["first", "last", "--files"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: first
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
    Cannot locate RECORD or installed-files.txt
    ---
    Name: last
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
      last.py
    ");
    Ok(())
}

/// Quoted CSV filenames can contain line breaks that look like additional metadata fields.
#[test]
#[cfg(feature = "test-python")]
fn show_files_control_characters() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata = ChildPath::new(context.site_packages()).child("package-1.0.dist-info");
    metadata
        .child("METADATA")
        .write_str("Metadata-Version: 2.1\nName: package\nVersion: 1.0\n")?;
    metadata
        .child("RECORD")
        .write_str("ordinary.py,,\n\"file.py\nRequired-by: injected\",,\n\"before\rafter\",,\nansi-\x1b[31mred,,\n")?;
    // Keep backslash escapes visible in the snapshot.
    let mut filters = context.filters();
    filters.retain(|(_, replacement)| *replacement != "/$1");
    uv_snapshot!(filters, context.pip_show().args(["package", "--files"]), @r#"
    exit_code: 0 (success)
    ----- stdout -----
    Name: package
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
      ordinary.py
      "file.py\nRequired-by: injected"
      "before\rafter"
      "ansi-\u{1b}[31mred"
    "#);
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_files_single_file_egg_info() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    ChildPath::new(context.site_packages())
        .child("legacy-1.0.egg-info")
        .write_str("Metadata-Version: 1.1\nName: legacy\nVersion: 1.0\n")?;

    uv_snapshot!(context.filters(), context.pip_show().args(["legacy", "--files"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: legacy
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
    Cannot locate RECORD or installed-files.txt
    ");
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_legacy_installed_files() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata = ChildPath::new(context.site_packages()).child("legacy-1.0.egg-info");
    metadata
        .child("PKG-INFO")
        .write_str("Metadata-Version: 1.1\nName: legacy\nVersion: 1.0\n")?;
    metadata.child("installed-files.txt").write_str(
        "PKG-INFO\r..\n\n./../legacy/__init__.py\r\n../../bin/legacy\n../legacy/link/../data.txt\n",
    )?;

    uv_snapshot!(context.filters(), context.pip_show().args(["legacy", "--files"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: legacy
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
      legacy-1.0.egg-info/PKG-INFO
      .
      legacy/__init__.py
      ../bin/legacy
      legacy/link/../data.txt
    ");
    Ok(())
}

/// The first parent component traverses the symlink into the source directory.
#[cfg(all(unix, feature = "test-python"))]
#[test]
fn show_legacy_files_symlinked_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let source = context.temp_dir.child("source/legacy.egg-info");
    source
        .child("PKG-INFO")
        .write_str("Metadata-Version: 1.1\nName: legacy\nVersion: 1.0\n")?;
    source
        .child("installed-files.txt")
        .write_str("../legacy.py\n")?;
    fs_err::os::unix::fs::symlink(
        source.path(),
        context.site_packages().join("legacy.egg-info"),
    )?;
    uv_snapshot!(context.filters(), context.pip_show().args(["legacy", "--files"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: legacy
    Version: 1.0
    Location: [SITE_PACKAGES]/
    Requires:
    Required-by:
    Files:
      legacy.egg-info/../legacy.py
    ");
    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_legacy_files_relative_target() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    context
        .temp_dir
        .child("site/legacy.egg-link")
        .write_str("src")?;
    let metadata = context.temp_dir.child("site/src/legacy.egg-info");
    metadata
        .child("PKG-INFO")
        .write_str("Metadata-Version: 1.1\nName: legacy\nVersion: 1.0\n")?;
    metadata
        .child("installed-files.txt")
        .write_str("../legacy.py\n")?;
    uv_snapshot!(context.filters(), context.pip_show().args(["--target", "site", "legacy", "--files"]), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: legacy
    Version: 1.0
    Location: [TEMP_DIR]/site/src
    Editable project location: [TEMP_DIR]/site/src
    Requires:
    Required-by:
    Files:
      legacy.py
    ");
    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_target() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str("MarkupSafe==2.1.3")?;

    let target = context.temp_dir.child("target");

    // Install packages to a target directory.
    context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--target")
        .arg(target.path())
        .assert()
        .success();

    // Show package in the target directory.
    uv_snapshot!(context.filters(), context.pip_show()
        .arg("markupsafe")
        .arg("--target")
        .arg(target.path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: markupsafe
    Version: 2.1.3
    Summary: Safely add untrusted strings to HTML/XML markup.
    License: BSD-3-Clause
    Location: [TEMP_DIR]/target
    Requires:
    Required-by:
    "
    );

    // Without --target, the package should not be found.
    uv_snapshot!(context.pip_show().arg("markupsafe"), @"
    exit_code: 1 (failure)
    ----- stderr -----
    warning: Package(s) not found for: markupsafe
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-pypi")]
fn show_prefix() -> Result<()> {
    let context = uv_test::test_context!("3.12");

    let requirements_txt = context.temp_dir.child("requirements.txt");
    requirements_txt.write_str("MarkupSafe==2.1.3")?;

    let prefix = context.temp_dir.child("prefix");

    // Install packages to a prefix directory.
    context
        .pip_install()
        .arg("-r")
        .arg("requirements.txt")
        .arg("--prefix")
        .arg(prefix.path())
        .assert()
        .success();

    // Show package in the prefix directory.
    uv_snapshot!(context.filters(), context.pip_show()
        .arg("markupsafe")
        .arg("--prefix")
        .arg(prefix.path()), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: markupsafe
    Version: 2.1.3
    Summary: Safely add untrusted strings to HTML/XML markup.
    License: BSD-3-Clause
    Location: [TEMP_DIR]/prefix/[PYTHON-LIB]/site-packages
    Requires:
    Required-by:
    "
    );

    // Without --prefix, the package should not be found.
    uv_snapshot!(context.pip_show().arg("markupsafe"), @"
    exit_code: 1 (failure)
    ----- stderr -----
    warning: Package(s) not found for: markupsafe
    "
    );

    Ok(())
}

#[test]
#[cfg(feature = "test-python")]
fn show_descriptive_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata = ChildPath::new(context.site_packages()).child("project-1.0.dist-info/METADATA");
    metadata.write_str(indoc! {"
        Metadata-Version: 2.4
        Name: project
        Version: 1.0
        Summary: Inspect \x1b[31mPython\x1b[0m packages
        Home-page: https://user:password@example.org/?ticket=private-token#fragment
        Project-URL: Homepage, https://example.org/other
        Author: =?utf-8?q?Ada=0D=0ALovelace?=
        Author-email: Ada <ada@example.org>
        License: Other
        License-Expression: MIT OR Apache-2.0
        Requires-Dist: dependency
    "})?;
    uv_snapshot!(context.filters(), context.pip_show().arg("project"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: project
    Version: 1.0
    Summary: Inspect Python packages
    Home-page: https://example.org/
    Author: Ada Lovelace
    Author-email: Ada <ada@example.org>
    License-Expression: MIT OR Apache-2.0
    Location: [SITE_PACKAGES]/
    Requires: dependency
    Required-by:
    ");
    Ok(())
}

/// Read independently usable fields when a requirement is malformed.
#[test]
#[cfg(feature = "test-python")]
fn show_partial_metadata() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let metadata = ChildPath::new(context.site_packages()).child("legacy-1.0.egg-info");
    metadata.write_str(indoc! {"
        Metadata-Version: 1.1
        Name: legacy
        Version: 1.0
        Summary: Legacy package
        Home-page: UNKNOWN
        Project-URL: Documentation, https://example.org/docs
        Project-URL: Home Page, https://example.org/?ticket=private-token
        Author:
        License: BSD
        Requires-Dist: ???
    "})?;
    uv_snapshot!(context.filters(), context.pip_show().arg("legacy"), @"
    exit_code: 0 (success)
    ----- stdout -----
    Name: legacy
    Version: 1.0
    Summary: Legacy package
    Home-page: https://example.org/
    License: BSD
    Location: [SITE_PACKAGES]/
    Required-by:
    ");
    Ok(())
}
