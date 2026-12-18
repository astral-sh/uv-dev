//! Paths for commands a user can run from the shell that invoked `uv`.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use uv_fs::{CWD, Simplified};
use uv_static::EnvVars;

use crate::shlex::path_argument;
use crate::{Shell, shlex_argument};

/// Capture the shell's working directory before applying `--directory`.
pub static SHELL_CWD: LazyLock<Option<PathBuf>> = LazyLock::new(|| std::env::current_dir().ok());

/// A new `uv` invocation inherits the environment, but not the current `--directory` flag.
pub static UV_COMMAND_DIR: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| SHELL_CWD.as_deref().map(uv_command_dir));

fn uv_command_dir(shell_cwd: &Path) -> PathBuf {
    if let Some(inherited) = std::env::var_os(EnvVars::UV_WORKING_DIR)
        .or_else(|| std::env::var_os(EnvVars::UV_WORKING_DIRECTORY))
    {
        shell_cwd.join(inherited)
    } else {
        shell_cwd.to_owned()
    }
}

/// Quote a path for display in a suggested `uv` invocation.
/// Use [`uv_command_path_argument`] to supply a literal argument to [`crate::shlex_join`].
pub fn uv_command_path(path: &Path) -> Option<String> {
    shlex_argument(uv_command_path_argument(path), Shell::from_env())
}

/// Return an unquoted path argument relative to the next `uv` invocation when possible.
/// Prefix option-like filenames so they can be passed directly to [`crate::shlex_join`].
pub fn uv_command_path_argument(path: &Path) -> PathBuf {
    rebase_path(path, &CWD, UV_COMMAND_DIR.as_deref())
}

fn rebase_path(path: &Path, cwd: &Path, command_dir: Option<&Path>) -> PathBuf {
    let path = cwd.join(path);
    let path = path.simplified();
    let path = command_dir
        .and_then(|dir| path.strip_prefix(dir.simplified()).ok())
        .unwrap_or(path);
    path_argument(path).into_owned()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use temp_env::with_vars;
    use uv_static::EnvVars;

    use super::{rebase_path, uv_command_dir};
    use crate::{Shell, shlex_join};

    #[test]
    fn directory_flag_is_not_inherited() {
        let shell_cwd = Path::new("project");
        let cwd = shell_cwd.join("app");
        let command_dir = with_vars(
            [
                (EnvVars::UV_WORKING_DIR, None::<&str>),
                (EnvVars::UV_WORKING_DIRECTORY, None),
            ],
            || uv_command_dir(shell_cwd),
        );
        let path = rebase_path(Path::new("my script.py"), &cwd, Some(&command_dir));
        assert_eq!(path, Path::new("app").join("my script.py"));
        assert_eq!(
            shlex_join(
                [OsStr::new("--script"), path.as_os_str()],
                Some(Shell::Bash)
            )
            .as_deref(),
            Some(if cfg!(windows) {
                r"--script 'app\my script.py'"
            } else {
                "--script 'app/my script.py'"
            })
        );
    }

    #[test]
    fn inherited_working_directory() {
        let shell_cwd = Path::new("project");
        let cwd = shell_cwd.join("app");
        let command_dir = with_vars([(EnvVars::UV_WORKING_DIR, Some("app"))], || {
            uv_command_dir(shell_cwd)
        });
        assert_eq!(
            rebase_path(Path::new("-script.py"), &cwd, Some(&command_dir)),
            Path::new(".").join("-script.py")
        );
        assert_eq!(
            rebase_path(Path::new("."), &cwd, Some(&command_dir)),
            Path::new(".")
        );
    }
}
