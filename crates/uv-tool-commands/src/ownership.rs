use std::collections::BTreeSet;
use std::io;
#[cfg(windows)]
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use uv_normalize::PackageName;
use uv_tool::{InstalledTools, Tool};

pub(super) type Receipts = [(PackageName, Result<Tool, uv_tool::Error>)];

/// Return the launchers that still belong to this environment. A receipt can outlive
/// a launcher, e.g., when another tool takes over the command with `--force`.
pub(super) fn owned_launchers(
    tools: &InstalledTools,
    name: &PackageName,
    previous: Option<&Path>,
    paths: impl IntoIterator<Item = PathBuf>,
    remaining: Option<&Receipts>,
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

    if cfg!(windows) && !owned.is_empty() {
        let receipts = if let Some(remaining) = remaining {
            remaining
        } else {
            &tools.tools()?
        };
        exclude_shared_launchers(tools, name, receipts, &mut owned)?;
    }
    Ok(owned)
}

/// Two tools can ship identical Windows binaries. Don't unlink a command
/// if another installed tool can still claim it.
fn exclude_shared_launchers(
    tools: &InstalledTools,
    name: &PackageName,
    receipts: &Receipts,
    owned: &mut BTreeSet<PathBuf>,
) -> anyhow::Result<()> {
    for (other, receipt) in receipts {
        if other == name {
            continue;
        }
        let Ok(receipt) = receipt else { continue };
        for entry in receipt.entrypoints() {
            let shared = owned.iter().any(|path| {
                uv_fs::is_same_file_allow_missing(path, &entry.install_path) == Some(true)
            });
            if !shared || !belongs_to(&tools.tool_dir(other), &entry.install_path)? {
                continue;
            }

            // A copy installed through a symlink needs both the link and
            // its target. Unlinking an independent alias is still safe.
            let mut launcher = entry.install_path.clone();
            loop {
                owned.retain(|path| !same_directory_entry(path, &launcher));
                if owned.is_empty() {
                    return Ok(());
                }
                if !launcher.is_symlink() {
                    break;
                }
                let target = fs_err::read_link(&launcher)?;
                launcher.pop();
                launcher.push(target);
            }
        }
    }
    Ok(())
}

/// File identity alone cannot distinguish two links to the same file.
fn same_directory_entry(left: &Path, right: &Path) -> bool {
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
