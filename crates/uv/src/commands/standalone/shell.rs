//! Configure shell profiles for a standalone install. Existing profiles can already
//! source the shared `env` file created by the standalone installer or rustup.

#[cfg(windows)]
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Result, ensure};
use uv_command_support::Printer;

use super::env_path;

pub(super) fn configure(directory: &Path, printer: Printer) -> Result<()> {
    let posix = cfg!(unix) || std::env::var_os("UV_INTERNAL__INSTALLER_POSIX").is_some();
    if posix && uv_shell::Shell::contains_path(directory) {
        return Ok(());
    }
    ensure!(
        !directory.to_string_lossy().contains(['\n', '\r']),
        "Cannot add a path containing a newline to the shell configuration"
    );
    if let Some(path) = env_path("GITHUB_PATH") {
        let mut file = fs_err::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        writeln!(file, "{}", directory.display())?;
    }
    if posix {
        return posix::configure(directory, printer);
    }
    #[cfg(windows)]
    if uv_shell::prepend_path(directory)? {
        writeln!(printer.stderr(), "Restart your shell to use uv")?;
    }
    Ok(())
}

mod posix {
    use std::fmt::Write as _;
    use std::io::{ErrorKind, Write as _};
    use std::path::Path;

    use anyhow::{Context, Result};
    use uv_command_support::Printer;
    use uv_static::EnvVars;

    use super::env_path;
    use crate::commands::standalone::cargo_home;

    /// Produce a double-quoted path, including a late-bound `$HOME` where possible.
    fn expression(path: &Path, home: &Path, fish: bool) -> Result<String> {
        let (prefix, path) = match path.strip_prefix(home) {
            Ok(relative) if env_path(EnvVars::HOME).is_some() => ("$HOME/", relative),
            _ => ("", path),
        };
        let value = path
            .to_str()
            .context("Expected a UTF-8 installation directory")?;
        #[cfg(windows)]
        let value = if path.is_absolute() {
            let output = std::process::Command::new("cygpath")
                .arg("-u")
                .arg(path)
                .output()?;
            anyhow::ensure!(
                output.status.success(),
                "Could not convert `{value}` to a POSIX path"
            );
            String::from_utf8(output.stdout)?
                .trim_end_matches(['\n', '\r'])
                .to_owned()
        } else {
            value.replace('\\', "/")
        };
        let mut result = format!("\"{prefix}");
        for c in value.chars() {
            if matches!(c, '"' | '\\' | '$') || (c == '`' && !fish) {
                result.push('\\');
            }
            result.push(c);
        }
        result.push('"');
        Ok(result)
    }

    fn create_env(path: &Path, text: &str) -> Result<()> {
        if path.is_file() {
            return Ok(());
        }
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("Missing profile directory")?)?;
        file.write_all(text.as_bytes())?;
        if let Err(err) = file.persist_noclobber(path)
            && (err.error.kind() != ErrorKind::AlreadyExists || !path.is_file())
        {
            return Err(err.error.into());
        }
        Ok(())
    }

    fn add_source(path: &Path, env: &str, fish: bool) -> Result<()> {
        let dot = format!(". {env}");
        let source = format!("source {env}");
        match fs_err::read(path) {
            Ok(bytes) => {
                if bytes.split(|&b| b == b'\n').any(|line| {
                    let line = line.trim_ascii();
                    line == dot.as_bytes() || line == source.as_bytes()
                }) {
                    return Ok(());
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                fs_err::create_dir_all(path.parent().context("Missing profile directory")?)?;
            }
            Err(err) => return Err(err.into()),
        }
        let mut file = fs_err::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let command = if fish { source } else { dot };
        file.write_all(format!("\n{command}\n").as_bytes())?;
        Ok(())
    }

    pub(super) fn configure(directory: &Path, printer: Printer) -> Result<()> {
        let home = match env_path(EnvVars::HOME) {
            Some(home) => home,
            None => etcetera::home_dir()?,
        };
        // Cargo places `env` and `env.fish` in the parent of its bin directory.
        let prefix = cargo_home().map(std::path::absolute).transpose()?;
        let root = prefix
            .as_deref()
            .filter(|prefix| {
                uv_fs::is_same_file_allow_missing(&prefix.join("bin"), directory) == Some(true)
            })
            .unwrap_or(directory);
        let env_path_sh = root.join("env");
        let dir = expression(directory, &home, false)?;
        create_env(
            &env_path_sh,
            &format!(
                "#!/bin/sh\ncase \":${{PATH-}}:\" in\n    *:{dir}:*) ;;\n    *) export PATH={dir}:\"${{PATH-}}\" ;;\nesac\n"
            ),
        )?;
        let env = expression(&env_path_sh, &home, false)?;
        add_source(&home.join(".profile"), &env, false)?;
        for name in [".bashrc", ".bash_profile", ".bash_login"] {
            let path = home.join(name);
            if path.is_file() {
                add_source(&path, &env, false)?;
            }
        }
        let zsh = env_path(EnvVars::ZDOTDIR).unwrap_or_else(|| home.clone());
        let rc = zsh.join(".zshrc");
        let rc = if rc.is_file() || !zsh.join(".zshenv").is_file() {
            rc
        } else {
            zsh.join(".zshenv")
        };
        add_source(&rc, &env, false)?;

        let fish_path = root.join("env.fish");
        let dir = expression(directory, &home, true)?;
        create_env(
            &fish_path,
            &format!("if not contains -- {dir} $PATH\n    set -gx PATH {dir} $PATH\nend\n"),
        )?;
        let fish = expression(&fish_path, &home, true)?;
        let config = env_path(EnvVars::XDG_CONFIG_HOME)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        add_source(&config.join("fish/conf.d/uv.env.fish"), &fish, true)?;
        writeln!(
            printer.stderr(),
            "Restart your shell or run `. {env}` (sh) or `source {fish}` (fish) to use uv"
        )?;
        Ok(())
    }
}
