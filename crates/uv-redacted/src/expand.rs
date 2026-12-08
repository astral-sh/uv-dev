use std::borrow::Cow;
use std::ops::Range;
use std::sync::LazyLock;

/// Expand pip-style environment variables in a requirement. For each change, record its
/// byte range in the expanded string and its original variable spelling.
pub fn expand_env_vars_with<'a>(
    s: &'a str,
    mut record: impl FnMut(Range<usize>, &'a str),
) -> Cow<'a, str> {
    // Generate the project root, to be used via the `${PROJECT_ROOT}`
    // environment variable.
    static PROJECT_ROOT_FRAGMENT: LazyLock<String> = LazyLock::new(|| {
        std::env::current_dir().map_or_else(
            |_| "${PROJECT_ROOT}".to_owned(),
            |path| path.to_string_lossy().into_owned(),
        )
    });

    let mut expanded = None;
    let mut previous_end = 0;
    for (start, _) in s.match_indices("${") {
        let remaining = &s[start + 2..];
        let Some(length) = remaining
            .bytes()
            .position(|byte| !byte.is_ascii_uppercase() && !byte.is_ascii_digit() && byte != b'_')
        else {
            continue;
        };
        if length == 0 || remaining.as_bytes()[length] != b'}' {
            continue;
        }

        let name = &remaining[..length];
        let end = start + 2 + length + 1;
        let expanded = expanded.get_or_insert_with(|| String::with_capacity(s.len()));
        expanded.push_str(&s[previous_end..start]);
        let offset = expanded.len();
        match std::env::var(name) {
            Ok(value) => expanded.push_str(&value),
            Err(_) if name == "PROJECT_ROOT" => expanded.push_str(&PROJECT_ROOT_FRAGMENT),
            Err(_) => expanded.push_str(&s[start..end]),
        }
        if expanded[offset..] != s[start..end] {
            record(offset..expanded.len(), &s[start..end]);
        }
        previous_end = end;
    }

    if let Some(mut expanded) = expanded {
        expanded.push_str(&s[previous_end..]);
        Cow::Owned(expanded)
    } else {
        Cow::Borrowed(s)
    }
}
