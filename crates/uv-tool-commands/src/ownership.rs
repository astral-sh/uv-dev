use std::collections::BTreeSet;
use std::io;
#[cfg(windows)]
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use uv_normalize::PackageName;
use uv_tool::InstalledTools;

/// Return the launchers that still belong to this environment. A receipt can outlive
/// a launcher, e.g., when another tool takes over the command with `--force`.
pub(super) fn owned_launchers(
    tools: &InstalledTools,
    name: &PackageName,
    previous: Option<&Path>,
    paths: impl IntoIterator<Item = PathBuf>,
) -> anyhow::Result<BTreeSet<PathBuf>> {
    let environment = tools.tool_dir(name);
    // Unix links refer to the final installation path. Windows copies need
    // to be compared with the scripts from before the update.
    let source = if cfg!(windows) {
        previous.unwrap_or(&environment)
    } else {
        &environment
    };
    let mut owned = BTreeSet::new();
    for path in paths {
        if belongs_to(source, &path)? {
            owned.insert(path);
        }
    }

    // Windows exports copies. If two tools with matching receipts ship identical
    // binaries, neither can safely remove the shared command while both are installed.
    #[cfg(windows)]
    if !owned.is_empty() {
        for (other, receipt) in tools.tools()? {
            if other == *name {
                continue;
            }
            let Ok(receipt) = receipt else { continue };
            for entry in receipt.entrypoints() {
                let shared = |path: &PathBuf| same_launcher(path, &entry.install_path);
                if owned.iter().any(shared)
                    && belongs_to(&tools.tool_dir(&other), &entry.install_path)?
                {
                    owned.retain(|path| !shared(path));
                }
            }
        }
    }
    Ok(owned)
}

/// Two receipts compete for a launcher only if they name the same directory entry.
#[cfg(windows)]
fn same_launcher(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let Some((left_parent, right_parent)) = left.parent().zip(right.parent()) else {
        return false;
    };
    if uv_fs::is_same_file_allow_missing(left_parent, right_parent) != Some(true) {
        return false;
    }
    if left.file_name() == right.file_name() {
        return true;
    }
    if uv_fs::is_same_file_allow_missing(left, right) != Some(true) {
        return false;
    }

    // Different spellings can resolve to one entry on Windows. If both names
    // occur in the directory, they are separate links to the same file. Leave
    // the launcher alone if we cannot establish that the entries are distinct.
    let Ok(entries) = fs_err::read_dir(left_parent) else {
        return true;
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            Some(name.as_os_str()) == left.file_name()
                || Some(name.as_os_str()) == right.file_name()
        })
        .nth(1)
        .is_none()
}

fn belongs_to(environment: &Path, launcher: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    let metadata = fs_err::symlink_metadata(launcher);
    // A Windows launcher may have been copied through a destination symlink.
    // Compare the file it points to, but only remove the recorded path.
    #[cfg(windows)]
    let metadata = fs_err::metadata(launcher);
    let metadata = match metadata {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    let Some(filename) = launcher.file_name() else {
        return Ok(false);
    };

    #[cfg(unix)]
    {
        if !metadata.is_symlink() {
            return Ok(false);
        }
        let source = fs_err::read_link(launcher)?;
        if !source.is_absolute() || source.file_name() != Some(filename) {
            return Ok(false);
        }
        let scripts = environment.join("bin");
        // Wheel data can live in a subdirectory of `bin`. Resolve its nearest
        // existing parent in case the directory is gone. Don't follow the script
        // itself, which may point into the cache.
        for parent in source.ancestors().skip(1) {
            if uv_fs::is_same_file_allow_missing(parent, &scripts) == Some(true) {
                return Ok(true);
            }
            match fs_err::canonicalize(parent) {
                Ok(parent) => {
                    return Ok(fs_err::canonicalize(&scripts)
                        .is_ok_and(|scripts| parent.starts_with(scripts)));
                }
                Err(err)
                    if err.kind() == io::ErrorKind::NotFound
                        && parent.file_name().is_some()
                        && !parent.is_symlink() => {}
                Err(_) => break,
            }
        }
        Ok(false)
    }

    #[cfg(windows)]
    {
        if !metadata.is_file() {
            return Ok(false);
        }
        let mut directories = vec![environment.join("Scripts")];
        while let Some(directory) = directories.pop() {
            let source = directory.join(filename);
            if source.is_file() && files_match(&source, launcher, metadata.len())? {
                return Ok(true);
            }
            // Wheel data can install scripts in subdirectories of Scripts.
            directories.extend(uv_fs::directories(directory)?);
        }
        Ok(false)
    }
}

#[cfg(windows)]
fn files_match(source: &Path, launcher: &Path, length: u64) -> io::Result<bool> {
    let source = fs_err::File::open(source)?;
    if source.metadata()?.len() != length {
        return Ok(false);
    }
    let mut source = BufReader::new(source);
    let mut launcher = BufReader::new(fs_err::File::open(launcher)?);
    loop {
        let left = source.fill_buf()?;
        let right = launcher.fill_buf()?;
        let count = left.len().min(right.len());
        if count == 0 {
            return Ok(left.is_empty() && right.is_empty());
        }
        if left[..count] != right[..count] {
            return Ok(false);
        }
        source.consume(count);
        launcher.consume(count);
    }
}
