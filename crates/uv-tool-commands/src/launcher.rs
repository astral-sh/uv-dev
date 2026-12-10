use std::io;
#[cfg(windows)]
use std::io::{BufRead, BufReader};
use std::path::Path;

#[cfg(unix)]
use crate::ownership::same_destination;
use crate::ownership::scripts_directory;

/// Check whether the launcher matches a script in this environment. On Windows more
/// than one environment can contain an identical copy, so also check competing receipts.
pub(super) fn owns_executable(tool_dir: &Path, path: &Path) -> io::Result<bool> {
    let Some(filename) = path.file_name() else {
        return Ok(false);
    };
    let metadata = match fs_err::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    #[cfg(unix)]
    {
        if !metadata.is_symlink() {
            return Ok(false);
        }
        let source = fs_err::read_link(path)?;
        if source.file_name() != Some(filename) || !source.is_absolute() {
            return Ok(false);
        }
        // The script can be missing after an upgrade. Compare environment directories
        // to recognize aliases and `..` in `UV_TOOL_DIR`, but never walk past a `..` that
        // could have taken the script outside the tool's bin directory.
        let bin = scripts_directory(tool_dir);
        Ok(source
            .ancestors()
            .skip(1)
            .take_while(|dir| !dir.ends_with(".."))
            .any(|dir| same_destination(dir, &bin)))
    }
    #[cfg(windows)]
    {
        // Windows exports a copy, so compare its contents to the installed script.
        if !metadata.is_file() {
            return Ok(false);
        }
        let mut directories = vec![scripts_directory(tool_dir)];
        while let Some(directory) = directories.pop() {
            let source = directory.join(filename);
            if source.is_file() && files_match(&source, path, metadata.len())? {
                return Ok(true);
            }
            // A data file may be installed below a subdirectory of Scripts.
            if directory.is_dir() {
                for entry in fs_err::read_dir(directory)? {
                    let entry = entry?;
                    if entry.file_type()?.is_dir() {
                        directories.push(entry.path());
                    }
                }
            }
        }
        Ok(false)
    }
}

#[cfg(windows)]
fn files_match(source: &Path, path: &Path, length: u64) -> io::Result<bool> {
    let source = fs_err::File::open(source)?;
    if length != source.metadata()?.len() {
        return Ok(false);
    }
    let mut source = BufReader::new(source);
    let mut target = BufReader::new(fs_err::File::open(path)?);
    loop {
        let source_bytes = source.fill_buf()?;
        let target_bytes = target.fill_buf()?;
        let length = source_bytes.len().min(target_bytes.len());
        if length == 0 {
            return Ok(source_bytes.is_empty() && target_bytes.is_empty());
        }
        if source_bytes[..length] != target_bytes[..length] {
            return Ok(false);
        }
        source.consume(length);
        target.consume(length);
    }
}
