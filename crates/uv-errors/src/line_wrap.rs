use uv_static::EnvVars;

/// Checks if line wrapping should be enabled.
///
/// Returns `false` if `UV_NO_WRAP` is set.
fn should_wrap_lines() -> bool {
    std::env::var_os(EnvVars::UV_NO_WRAP).is_none()
}

/// Gets the terminal width for wrapping.
///
/// Uses `width_override`, then the `COLUMNS` environment variable, and finally attempts to detect
/// the width from the terminal. Returns `None` if no width is available.
pub(crate) fn get_wrap_width(width_override: Option<usize>) -> Option<usize> {
    if !should_wrap_lines() {
        return None;
    }

    if let Some(width) = width_override {
        return Some(width);
    }

    if let Ok(cols) = std::env::var(EnvVars::COLUMNS) {
        if let Ok(width) = cols.parse::<usize>() {
            return Some(width);
        }
    }

    if let Some((terminal_size::Width(width), _)) = terminal_size::terminal_size() {
        return Some(width as usize);
    }

    None
}

/// Indent each non-empty line, including continuations wrapped at word boundaries.
/// A separate bullet indent keeps lists independent of the diagnostic prefix width.
///
/// Based on miette's `wrap()` implementation from:
/// <https://github.com/zkat/miette/blob/v7.2.0/src/handlers/graphical.rs#L876-L909>
pub(crate) fn wrap_text(
    text: &str,
    width: Option<usize>,
    indent: usize,
    bullet_indent: Option<&str>,
) -> String {
    let indent = " ".repeat(indent);
    let options = width.map(|width| {
        textwrap::Options::new(width)
            .initial_indent(&indent)
            .subsequent_indent(&indent)
            .break_words(false)
            .word_separator(textwrap::WordSeparator::AsciiSpace)
            .word_splitter(textwrap::WordSplitter::NoHyphenation)
    });

    let mut wrapped = String::with_capacity(text.len());

    for (index, line) in text.split_terminator('\n').enumerate() {
        if index > 0 {
            wrapped.push('\n');
        }

        if line.is_empty() {
            continue;
        }

        // The first line follows the diagnostic label. On subsequent lines, keep the
        // bullet with its first word and align wrapped text under that word.
        if index > 0
            && let Some(prefix) = bullet_indent
            && let Some((spaces, item)) = line.split_once("- ")
            && spaces.bytes().all(|byte| byte == b' ')
        {
            if let Some(options) = &options {
                let marker = format!("{prefix}{spaces}- ");
                let hanging = " ".repeat(marker.len());
                let options = options
                    .clone()
                    .initial_indent(&marker)
                    .subsequent_indent(&hanging);
                wrapped.push_str(&textwrap::fill(item, options));
            } else {
                wrapped.push_str(prefix);
                wrapped.push_str(line);
            }
        } else if let Some(options) = &options {
            wrapped.push_str(&textwrap::fill(line, options));
        } else {
            wrapped.push_str(&indent);
            wrapped.push_str(line);
        }
    }

    wrapped
}
