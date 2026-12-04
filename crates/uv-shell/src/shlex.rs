use std::borrow::Cow;
use std::path::Path;

use uv_fs::Simplified;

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

impl Shell {
    /// Format the command the user can paste into their interactive shell.
    pub fn activation_command(self, scripts: &Path) -> String {
        match self {
            Self::Bash | Self::Zsh => format!("source {}", shlex_posix(scripts.join("activate"))),
            Self::Ksh => format!(". {}", shlex_posix(scripts.join("activate"))),
            Self::Fish => format!("source {}", shlex_posix(scripts.join("activate.fish"))),
            Self::Nushell => format!("overlay use {}", shlex_posix(scripts.join("activate.nu"))),
            Self::Csh => format!("source {}", shlex_posix(scripts.join("activate.csh"))),
            Self::Powershell | Self::Cmd => shlex_windows(scripts.join("activate"), self),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shlex_posix;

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
