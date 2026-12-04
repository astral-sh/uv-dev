//! Render virtual environment activation scripts.

use std::borrow::Cow;
use std::io;
use std::path::Path;

use itertools::Itertools;
use regex::{Captures, regex};

use uv_fs::{PythonExt, Simplified};
use uv_pypi_types::Scheme;
use uv_shell::quote_posix;

use crate::batch;

/// Replace `{{ NAME }}` placeholders.
fn render_template<'a>(template: &'a str, replacements: &[(&str, &str)]) -> Cow<'a, str> {
    regex!(r"\{\{ ([A-Z0-9_]+) \}\}").replace_all(template, |captures: &Captures<'_>| {
        let (placeholder, [key]) = captures.extract();
        match replacements.iter().find(|(name, _)| *name == key) {
            Some((_, value)) => Cow::Borrowed(*value),
            None => Cow::Owned(placeholder.to_owned()),
        }
    })
}

pub(crate) fn write(
    scripts: &Path,
    location: &str,
    prompt: &str,
    relocatable: bool,
    scheme: &Scheme,
) -> io::Result<()> {
    // All templates can insert this fixed platform name verbatim.
    let bin_name = if cfg!(windows) { "Scripts" } else { "bin" };

    // Use the same filename for the embedded template and the generated script.
    macro_rules! write_script {
        ($name:literal $(, $key:literal => $value:expr)* $(,)?) => {
            fs_err::write(
                scripts.join($name),
                render_template(
                    include_str!(concat!("activator/", $name)),
                    &[("BIN_NAME", bin_name), $(($key, $value)),*],
                )
                .as_bytes(),
            )?
        };
    }

    // Substitute complete expressions so a literal path and a runtime lookup
    // for a relocatable environment can use the same template.
    let directory = |relocated: &str, quote: fn(&str) -> String| {
        if relocatable {
            relocated.to_owned()
        } else {
            quote(location)
        }
    };
    write_script!(
        "activate",
        "RELOCATABLE" => if relocatable { "true" } else { "false" },
        "VIRTUAL_ENV_DIR" => &directory(
            r#"''"$(dirname -- "$(dirname -- "$(realpath -- "$SCRIPT_PATH")")")"''"#,
            quote_posix,
        ),
        "VIRTUAL_PROMPT" => prompt,
    );

    // csh has no way to determine its own script location.
    if !relocatable {
        write_script!(
            "activate.csh",
            "VIRTUAL_ENV_DIR" => &quote_posix(location),
            "VIRTUAL_PROMPT" => prompt,
        );
    }

    write_script!(
        "activate.fish",
        "VIRTUAL_ENV_DIR" => &directory(
            "''(dirname -- (dirname -- (realpath -- (status -f))))''",
            quote_posix,
        ),
        "VIRTUAL_PROMPT" => prompt,
    );

    write_script!(
        "activate.nu",
        "VIRTUAL_ENV_DIR" => &directory("(path self | path dirname | path dirname)", quote_posix),
        "VIRTUAL_PROMPT" => prompt,
    );

    write_script!(
        "activate.ps1",
        "VIRTUAL_PROMPT" => prompt,
        "PATH_SEP" => if cfg!(windows) { ";" } else { ":" },
    );

    let batch = render_template(
        include_str!("activator/activate.bat"),
        &[
            ("BIN_NAME", bin_name),
            ("VIRTUAL_ENV_DIR", &batch::path(location, relocatable)),
            ("VIRTUAL_PROMPT", &batch::prompt(prompt)),
        ],
    );
    // cmd can parse the remainder of an overlong line as a separate command.
    let batch = if batch.lines().any(|line| line.len() > 8191) {
        "@echo The activation script exceeds the cmd line length limit. >&2\r\n@exit /b 1\r\n"
    } else {
        &batch
    };
    fs_err::write(scripts.join("activate.bat"), batch)?;
    write_script!("deactivate.bat");
    write_script!("pydoc.bat");

    let python_prompt = format!(r#"b"{}".decode("utf-8")"#, prompt.as_bytes().escape_ascii());
    write_script!("activate.xsh", "VIRTUAL_PROMPT" => &python_prompt);

    let relative_site_packages = [&scheme.purelib, &scheme.platlib]
        .into_iter()
        .dedup()
        .map(|path| {
            pathdiff::diff_paths(path, &scheme.scripts)
                .expect("Failed to calculate relative path to site-packages")
                .simplified()
                .escape_for_python()
        })
        .join(", ");
    write_script!(
        "activate_this.py",
        "VIRTUAL_PROMPT" => &python_prompt,
        "RELATIVE_SITE_PACKAGES" => &relative_site_packages,
    );
    Ok(())
}
