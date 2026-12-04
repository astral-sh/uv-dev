use std::borrow::Cow;
use std::path::Path;

use uv_fs::{CWD, Simplified};

use crate::Shell;

/// Quote a path for use in a POSIX-compatible shell command.
pub fn shlex_posix(executable: impl AsRef<Path>) -> String {
    let executable = executable.as_ref().portable_display().to_string();
    if !executable.is_empty()
        && executable
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&byte))
    {
        executable
    } else {
        quote_posix(&executable)
    }
}

pub fn quote_posix(value: &str) -> String {
    format!("'{}'", escape_posix_for_single_quotes(value))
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

/// Quote a literal word for csh and tcsh.
pub fn quote_csh(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for character in value.chars() {
        match character {
            // Escape these outside single quotes. History expansion applies even
            // inside quotes, and tcsh's `backslash_quote` changes how it reads
            // backslashes inside quotes.
            '\'' => quoted.push_str(r"'\''"),
            '\\' => quoted.push_str(r"'\\'"),
            '!' => quoted.push_str(r"'\!'"),
            character => quoted.push(character),
        }
    }
    quoted.push('\'');
    quoted
}

/// Quote a literal string for Nushell. Double quotes only interpolate expressions
/// when prefixed with a dollar sign.
pub fn quote_nushell(value: &str) -> String {
    quote_backslash(value, '"')
}

/// Fish recognizes backslash escapes even inside single quotes.
pub fn quote_fish(value: &str) -> String {
    quote_backslash(value, '\'')
}

fn quote_backslash(value: &str, delimiter: char) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push(delimiter);
    for character in value.chars() {
        if character == '\\' || character == delimiter {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push(delimiter);
    quoted
}

/// PowerShell recognizes typographic single quotes as string delimiters too.
pub fn quote_powershell(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for character in value.chars() {
        if matches!(character, '\'' | '‘' | '’' | '‚' | '‛') {
            quoted.push(character);
        }
        quoted.push(character);
    }
    quoted.push('\'');
    quoted
}

impl Shell {
    /// Format the command the user can paste into their interactive shell.
    pub fn activation_command(self, scripts: &Path) -> Option<String> {
        let (command, name, quote): (_, _, fn(&str) -> String) = match self {
            Self::Bash | Self::Zsh => ("source ", "activate", quote_posix),
            Self::Ksh => (". ", "activate", quote_posix),
            Self::Fish => ("source ", "activate.fish", quote_fish),
            Self::Csh => ("source ", "activate.csh", quote_csh),
            Self::Nushell => ("overlay use ", "activate.nu", quote_nushell),
            Self::Powershell => ("& ", "activate.ps1", quote_powershell),
            Self::Cmd => ("", "activate", |path| format!(r#""{path}""#)),
        };
        let script = scripts.join(name);
        let native_path = matches!(self, Self::Powershell | Self::Cmd);
        let mut path = if native_path {
            script.user_display().to_string()
        } else {
            script.portable_display().to_string()
        };
        // Windows PowerShell tries wildcard matches before the literal path
        // and treats backticks as wildcard escapes.
        if cfg!(windows)
            && self == Self::Powershell
            && CWD.join(&script).to_string_lossy().contains(['[', '`'])
        {
            return None;
        }
        // PowerShell can resolve a literal Unix backslash as a directory separator
        // even in an absolute path. Select the filesystem provider explicitly.
        if cfg!(unix) && self == Self::Powershell && path.contains(['[', ']', '*', '?', '\\']) {
            let absolute = CWD.join(&script);
            path = format!("FileSystem::{}", absolute.simplified().display());
        } else if (self == Self::Powershell && Path::new(&path).is_relative())
            || path.starts_with(['-', '~'])
        {
            // A leading component can be an option, a home directory or a
            // PowerShell expression (e.g. 3.12/bin/activate.ps1).
            path.insert_str(
                0,
                if native_path && cfg!(windows) {
                    r".\"
                } else {
                    "./"
                },
            );
        }
        // Color stripping and terminal processing can remove quoting characters.
        if path.chars().any(char::is_control) {
            return None;
        }
        // Nushell expands runs of dots after resolving the path against the
        // working directory, even when the argument is quoted.
        if self == Self::Nushell
            && CWD.join(&script).iter().any(|part| {
                let bytes = part.as_encoded_bytes();
                bytes.len() >= 3 && bytes.iter().all(|&byte| byte == b'.')
            })
        {
            return None;
        }
        // Interactive cmd expands %variables% even in quotes, and may
        // expand !variables! depending on the caller's delayed expansion.
        if self == Self::Cmd && path.contains(['%', '!', '"']) {
            return None;
        }
        let simple = path.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || b"./-_".contains(&byte)
                || (native_path && cfg!(windows) && b":\\".contains(&byte))
        });
        if simple && self == Self::Powershell {
            return Some(path);
        }
        let argument = if simple { path } else { quote(&path) };
        Some(format!("{command}{argument}"))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{MAIN_SEPARATOR, Path};

    use super::shlex_posix;
    use crate::Shell;

    #[test]
    fn activation_commands() {
        let scripts = Path::new("Sam's! & tools");
        assert_eq!(
            Shell::Fish.activation_command(scripts).as_deref(),
            Some(r"source 'Sam\'s! & tools/activate.fish'")
        );
        assert_eq!(
            Shell::Csh.activation_command(scripts).as_deref(),
            Some(r"source 'Sam'\''s'\!' & tools/activate.csh'")
        );
        assert_eq!(
            Shell::Powershell.activation_command(scripts),
            Some(format!(
                "& '.{MAIN_SEPARATOR}Sam''s! & tools{MAIN_SEPARATOR}activate.ps1'"
            ))
        );
        assert_eq!(
            Shell::Cmd.activation_command(Path::new("a&b")),
            Some(format!(r#""a&b{MAIN_SEPARATOR}activate""#))
        );
        assert_eq!(Shell::Cmd.activation_command(Path::new("%USERNAME%")), None);
        assert_eq!(
            Shell::Fish.activation_command(Path::new("a\x1b'; echo x; #")),
            None
        );
        assert_eq!(
            Shell::Nushell.activation_command(Path::new("a/.../b")),
            None
        );
    }

    #[test]
    #[cfg(unix)]
    fn powershell_literal_backslash() {
        let scripts = uv_fs::CWD.join(r"ps\literal/bin");
        let command = Shell::Powershell.activation_command(&scripts);
        let absolute = scripts.join("activate.ps1");
        assert_eq!(
            command,
            Some(format!("& 'FileSystem::{}'", absolute.display()))
        );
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
