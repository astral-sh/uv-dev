use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use uv_normalize::PackageName;
use uv_tool::{Error, InstalledTools};

use crate::launcher::owns_executable;

/// If the interpreter is missing, the directory names alone cannot distinguish
/// a Windows virtual environment from one with a POSIX layout.
#[cfg(windows)]
pub(super) fn scripts_directories(tool_dir: &Path) -> Vec<PathBuf> {
    let python = uv_python_interpreter::virtualenv_python_executable(tool_dir);
    if python.ends_with("bin/python.exe") {
        vec![tool_dir.join("bin")]
    } else if python.is_file() {
        vec![tool_dir.join("Scripts")]
    } else {
        vec![tool_dir.join("bin"), tool_dir.join("Scripts")]
    }
}

/// Compare directory entries, without equating distinct symlinks to the same script.
pub(super) fn same_destination(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let (Some(a), Some(b)) = (left.file_name(), right.file_name()) else {
        return false;
    };
    if a.as_encoded_bytes().is_ascii()
        && b.as_encoded_bytes().is_ascii()
        && !a.eq_ignore_ascii_case(b)
    {
        return false;
    }
    let Some((parent, other)) = left.parent().zip(right.parent()) else {
        return false;
    };
    if uv_fs::is_same_file_allow_missing(parent, other) != Some(true) {
        return false;
    }
    if a == b {
        return true;
    }
    // Check the launcher itself. Two symlinks pointing to the same script
    // can be distinct entries, even if their spellings differ only in case.
    let (Ok(lhs), Ok(rhs)) = (
        fs_err::symlink_metadata(left),
        fs_err::symlink_metadata(right),
    ) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (lhs.dev(), lhs.ino()) != (rhs.dev(), rhs.ino()) {
            return false;
        }
        if lhs.nlink() == 1 {
            return true;
        }
    }
    #[cfg(windows)]
    if !lhs.is_file()
        || !rhs.is_file()
        || uv_fs::is_same_file_allow_missing(left, right) != Some(true)
    {
        return false;
    }
    // Hard links share a file identity but may be separate directory entries.
    let Ok(entries) = fs_err::read_dir(parent) else {
        return false;
    };
    let mut found = false;
    for entry in entries {
        let Ok(entry) = entry else { return false };
        if entry.file_name() == a || entry.file_name() == b {
            if found {
                return false;
            }
            found = true;
        }
    }
    found
}

/// Return only the destinations whose current launchers belong to this environment.
pub(super) fn owned_executables(
    tools: &InstalledTools,
    name: &PackageName,
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeSet<PathBuf>, Error> {
    let tool_dir = tools.tool_dir(name);
    let mut owned = BTreeSet::new();
    for path in paths {
        if owns_executable(&tool_dir, &path)? {
            owned.insert(path);
        }
    }
    // Copies of the same native binary can be byte-for-byte identical. Leave the file
    // alone if another installed tool can make the same claim to it.
    #[cfg(windows)]
    if !owned.is_empty() {
        for directory in uv_fs::directories(tools.root())? {
            let Some(other) = directory
                .file_name()
                .and_then(|file| file.to_str())
                .and_then(|name| name.parse::<PackageName>().ok())
            else {
                continue;
            };
            if &other == name {
                continue;
            }
            // An unreadable or malformed receipt supplies no competing claim.
            let Ok(Some(receipt)) = tools.get_tool_receipt(&other) else {
                continue;
            };
            for entry in receipt.entrypoints() {
                // The filesystem may fold non-ASCII names or expose a short-name
                // alias. When two regular files are the same copy, leave it alone.
                let claimed = |path: &PathBuf| {
                    uv_fs::is_same_file_allow_missing(path, &entry.install_path) == Some(true)
                };
                if owned.iter().any(claimed)
                    && owns_executable(&tools.tool_dir(&other), &entry.install_path)?
                {
                    owned.retain(|path| !claimed(path));
                }
            }
        }
    }
    Ok(owned)
}
