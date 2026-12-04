//! Quoting for the Windows batch activation script.

/// The path is inside double quotes with delayed expansion disabled. Windows paths
/// cannot contain a double quote, but cmd still expands percent signs inside quotes.
pub(crate) fn path(value: &str, relocatable: bool) -> String {
    // uv writes batch files on Unix too. If the path cannot be embedded in
    // a quoted batch argument, derive it from the script when cmd runs it.
    if relocatable || value.contains('"') {
        return "%~dp0..".to_owned();
    }
    value.replace('%', "%%")
}

/// Escape percent signs for batch parsing and bangs and carets for delayed
/// expansion. Insert double quotes only after cmd has parsed the assignment.
pub(crate) fn prompt(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("!_UV_QUOTE!"),
            '%' => escaped.push_str("%%"),
            '!' => escaped.push_str("^!"),
            '^' => escaped.push_str("^^"),
            _ => escaped.push(character),
        }
    }
    escaped
}
