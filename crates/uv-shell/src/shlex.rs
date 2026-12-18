use crate::{Shell, Simplified};
use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::Path;

/// Quote a path, if necessary, for safe use in a POSIX-compatible shell command.
pub fn shlex_posix(executable: impl AsRef<Path>) -> String {
    let executable = executable.as_ref().portable_display().to_string();
    if can_be_unquoted(&executable, None) {
        executable
    } else {
        single_quote_posix(&executable)
    }
}

fn single_quote_posix(argument: &str) -> String {
    format!("'{}'", escape_posix_for_single_quotes(argument))
}

fn can_be_unquoted(argument: &str, shell: Option<Shell>) -> bool {
    let safe_punctuation: &[u8] = match shell {
        Some(Shell::Powershell) => {
            // Quote parameters so PowerShell doesn't split `-p3.12` at the dot
            // or treat `-opt:` as expecting a value.
            if argument.starts_with('-') && argument.contains([':', '.']) {
                return false;
            }
            b"+:./-_\\"
        }
        Some(Shell::Cmd) => b"+:,./-_\\",
        // Nushell expands path components like `...` to `../..` in bare arguments.
        Some(Shell::Nushell)
            if argument
                .split('/')
                .any(|part| part.len() >= 3 && part.bytes().all(|byte| byte == b'.')) =>
        {
            return false;
        }
        Some(Shell::Nushell | Shell::Fish) => b"+:,./-_",
        // Zsh expands a leading `=` to the path of the named executable.
        Some(Shell::Zsh) if argument.starts_with('=') => return false,
        // Match Python's `shlex.quote` for POSIX shells.
        Some(Shell::Bash | Shell::Zsh | Shell::Ksh | Shell::Csh) | None => b"@%+=:,./-_",
    };
    !argument.is_empty()
        && argument
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || safe_punctuation.contains(&byte))
}

/// Escape a string for being used in single quotes in a POSIX-compatible shell command.
///
/// We want our scripts to support any POSIX shell. There are two kinds of quotes in POSIX:
/// Single and double quotes. In bash, single quotes must not contain another single
/// quote, you can't even escape it (<https://linux.die.net/man/1/bash> under "QUOTING").
/// Double quotes have escaping rules that differ from shell to shell, which we can't handle.
/// Bash has `$'\''`, but that's not universal enough.
///
/// As a solution, use implicit string concatenations, by putting the single quote into double
/// quotes.
pub fn escape_posix_for_single_quotes(string: &str) -> Cow<'_, str> {
    if string.contains('\'') {
        Cow::Owned(string.replace('\'', r#"'"'"'"#))
    } else {
        Cow::Borrowed(string)
    }
}

/// Quote one literal argument for display in a shell command. With no known shell,
/// use POSIX syntax. Return `None` if the argument cannot be shown literally on one line.
pub fn shlex_argument(argument: impl AsRef<OsStr>, shell: Option<Shell>) -> Option<String> {
    let argument = argument.as_ref().to_str()?;
    if argument.chars().any(char::is_control) {
        return None;
    }
    if can_be_unquoted(argument, shell) {
        return Some(argument.to_owned());
    }

    match shell {
        Some(Shell::Cmd) => {
            // Command Prompt expands variables even inside double quotes, so omit
            // suggestions that can change with %VAR% or delayed !VAR! expansion.
            if argument.contains(['%', '!', '"']) {
                return None;
            }
            // Double trailing backslashes so they don't escape the closing quote in argv.
            let suffix = &argument[argument.trim_end_matches('\\').len()..];
            Some(format!(r#""{argument}{suffix}""#))
        }
        Some(Shell::Powershell) => {
            // PowerShell consumes `--%` even when quoted and stops parsing subsequent arguments.
            if argument == "--%" {
                return None;
            }
            // We can't detect the shell's native argument passing mode. Legacy mode
            // drops empty arguments and interprets double quotes even inside single quotes.
            if argument.is_empty() || argument.contains('"') {
                return None;
            }
            // PowerShell treats typographic apostrophes as delimiters too.
            let mut quoted = String::from("'");
            for ch in argument.chars() {
                if matches!(ch, '\'' | '\u{2018}'..='\u{201b}') {
                    quoted.push(ch);
                }
                quoted.push(ch);
            }
            quoted.push('\'');
            Some(quoted)
        }
        Some(Shell::Fish) => {
            let escaped = argument.replace('\\', "\\\\").replace('\'', "\\'");
            Some(format!("'{escaped}'"))
        }
        Some(Shell::Nushell) => {
            // Use a literal string so interpolation cannot change the argument.
            (!argument.contains('\'')).then(|| format!("'{argument}'"))
        }
        Some(Shell::Csh) if argument.contains('!') => None,
        Some(Shell::Bash | Shell::Zsh | Shell::Ksh | Shell::Csh) | None => {
            Some(single_quote_posix(argument))
        }
    }
}

/// Join literal arguments for display, preserving empty arguments and word boundaries.
/// Return `None` if any argument cannot be passed literally.
pub fn shlex_join(
    arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
    shell: Option<Shell>,
) -> Option<String> {
    let mut command = String::new();
    for argument in arguments {
        if !command.is_empty() {
            command.push(' ');
        }
        command.push_str(&shlex_argument(argument, shell)?);
    }
    Some(command)
}

/// Quote a path for use as an argument, e.g., `uv lock --script 'my script.py'`.
/// The caller chooses the working directory and whether the path should be relative.
pub fn shlex_path(path: impl AsRef<Path>, shell: Option<Shell>) -> Option<String> {
    let path = path.as_ref();
    shlex_argument(path_argument(path.simplified()).as_os_str(), shell)
}

/// Prepare a literal path argument before shell quoting.
pub(crate) fn path_argument(path: &Path) -> Cow<'_, Path> {
    if path.as_os_str().is_empty() {
        return Cow::Borrowed(Path::new("."));
    }
    // Prefix option-like filenames so the command parses them as paths.
    if path.as_os_str().as_encoded_bytes().starts_with(b"-") {
        return Cow::Owned(Path::new(".").join(path));
    }
    Cow::Borrowed(path)
}

/// Quote a path, if necessary, for safe use in `PowerShell` and `cmd`.
pub fn shlex_windows(executable: impl AsRef<Path>, shell: Shell) -> String {
    // Convert to a display path.
    let executable = executable.as_ref().user_display().to_string();

    // Wrap the executable in quotes (and a `&` invocation on PowerShell), if it contains spaces.
    if executable.contains(' ') {
        if shell == Shell::Powershell {
            // For PowerShell, wrap in a `&` invocation.
            format!("& \"{executable}\"")
        } else {
            // Otherwise, assume `cmd`, which doesn't need the `&`.
            format!("\"{executable}\"")
        }
    } else {
        executable
    }
}

#[cfg(test)]
mod tests {
    use super::{Shell, shlex_argument, shlex_join, shlex_path, shlex_posix};

    #[test]
    fn literal_arguments() {
        assert_eq!(shlex_argument("--check", None).as_deref(), Some("--check"));
        assert_eq!(shlex_argument("", None).as_deref(), Some("''"));
        assert_eq!(
            shlex_argument("", Some(Shell::Cmd)).as_deref(),
            Some(r#""""#)
        );
        assert_eq!(shlex_argument("one\ntwo", None), None);
        assert_eq!(
            shlex_argument("it's $here.py", None).as_deref(),
            Some(r#"'it'"'"'s $here.py'"#)
        );
    }

    #[test]
    fn join_arguments() {
        assert_eq!(
            shlex_join(["--", "", "a b"], None).as_deref(),
            Some("-- '' 'a b'")
        );
        assert_eq!(shlex_join(["run", "%user%"], Some(Shell::Cmd)), None);
        assert_eq!(
            shlex_join(
                ["before", "--%", "one word", "after"],
                Some(Shell::Powershell)
            ),
            None
        );
    }

    #[test]
    fn path_arguments() {
        assert_eq!(
            shlex_path("my script.py", Some(Shell::Bash)).as_deref(),
            Some("'my script.py'")
        );
        assert_eq!(
            shlex_path("-script.py", Some(Shell::Cmd)).as_deref(),
            Some(if cfg!(windows) {
                r".\-script.py"
            } else {
                "./-script.py"
            })
        );
        assert_eq!(shlex_path("", None).as_deref(), Some("."));
    }

    #[test]
    fn command_prompt() {
        let shell = Some(Shell::Cmd);
        assert_eq!(
            shlex_path("café.py", shell).as_deref(),
            Some(r#""café.py""#)
        );
        assert_eq!(
            shlex_path(r"\\?\C:\scripts.\my file.py", shell).as_deref(),
            Some(r#""\\?\C:\scripts.\my file.py""#)
        );
        assert_eq!(
            shlex_argument(r"my dir\", shell).as_deref(),
            Some(r#""my dir\\""#)
        );
        assert_eq!(shlex_path("%username%.py", shell), None);
        assert_eq!(shlex_path("!name!.py", shell), None);
    }

    #[test]
    fn powershell_arguments() {
        let shell = Some(Shell::Powershell);
        assert_eq!(
            shlex_path("it's $here.py", shell).as_deref(),
            Some("'it''s $here.py'")
        );
        assert_eq!(
            shlex_path("Alice’s.py", shell).as_deref(),
            Some("'Alice’’s.py'")
        );
        assert_eq!(
            shlex_path(r"\\?\UNC\server\share\my script.py", shell).as_deref(),
            Some(r"'\\?\UNC\server\share\my script.py'")
        );
    }

    #[test]
    fn powershell_parameters() {
        let shell = Some(Shell::Powershell);
        assert_eq!(shlex_argument("-opt:", shell).as_deref(), Some("'-opt:'"));
        assert_eq!(
            shlex_join(["pip", "install", "-p3.12", "-rrequirements.txt"], shell).as_deref(),
            Some("pip install '-p3.12' '-rrequirements.txt'")
        );
        assert_eq!(shlex_argument("--check", shell).as_deref(), Some("--check"));
        assert_eq!(shlex_argument("--%x", shell).as_deref(), Some("'--%x'"));
    }

    #[test]
    fn powershell_commas() {
        let shell = Some(Shell::Powershell);
        assert_eq!(
            shlex_path("example.py,", shell).as_deref(),
            Some("'example.py,'")
        );
        assert_eq!(shlex_argument(",file", shell).as_deref(), Some("',file'"));
        assert_eq!(shlex_argument("a,,b", shell).as_deref(), Some("'a,,b'"));
        assert_eq!(
            shlex_path("example.py,", Some(Shell::Bash)).as_deref(),
            Some("example.py,")
        );
        assert_eq!(
            shlex_path("example.py,", Some(Shell::Cmd)).as_deref(),
            Some("example.py,")
        );
    }

    #[test]
    fn powershell_legacy_native_arguments() {
        let shell = Some(Shell::Powershell);
        assert_eq!(shlex_join(["before", "", "after"], shell), None);
        assert_eq!(shlex_argument("a\"b", shell), None);
        assert_eq!(shlex_path("", shell).as_deref(), Some("."));
    }

    #[test]
    fn fish_arguments() {
        assert_eq!(
            shlex_argument(r"two\\slashes' file.py", Some(Shell::Fish)).as_deref(),
            Some(r"'two\\\\slashes\' file.py'")
        );
    }

    #[test]
    fn zsh_equals_expansion() {
        let shell = Some(Shell::Zsh);
        assert_eq!(shlex_path("=python", shell).as_deref(), Some("'=python'"));
        assert_eq!(
            shlex_argument("name=value", shell).as_deref(),
            Some("name=value")
        );
        assert_eq!(
            shlex_argument("=python", Some(Shell::Bash)).as_deref(),
            Some("=python")
        );
    }

    #[test]
    fn nushell_multi_dot_paths() {
        let shell = Some(Shell::Nushell);
        assert_eq!(
            shlex_path(".../script.py", shell).as_deref(),
            Some("'.../script.py'")
        );
        assert_eq!(
            shlex_path("dir/..../script.py", shell).as_deref(),
            Some("'dir/..../script.py'")
        );
        assert_eq!(
            shlex_path("../script.py", shell).as_deref(),
            Some("../script.py")
        );
    }

    #[test]
    fn other_shells() {
        assert_eq!(
            shlex_path("my script.py", Some(Shell::Nushell)).as_deref(),
            Some("'my script.py'")
        );
        assert_eq!(shlex_argument("a!b", Some(Shell::Csh)), None);
    }

    #[test]
    fn posix_safe_path() {
        assert_eq!(shlex_posix("/usr/bin/python3.12"), "/usr/bin/python3.12");
    }

    #[test]
    fn posix_empty_path() {
        assert_eq!(shlex_posix(""), "''");
    }

    #[test]
    fn posix_path_with_metacharacters() {
        assert_eq!(
            shlex_posix("Testing's/$venv;activate"),
            r#"'Testing'"'"'s/$venv;activate'"#
        );
    }
}
