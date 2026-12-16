//! Index the paths a wheel will occupy after its data directories are moved.

use std::collections::hash_map::Entry;
#[cfg(any(windows, target_os = "macos"))]
use std::ffi::{OsStr, OsString};
use std::io;
#[cfg(any(windows, target_os = "macos"))]
use std::io::Write;
#[cfg(any(windows, target_os = "macos"))]
use std::path::Component;
use std::path::{Path, PathBuf};

use fs_err as fs;
use rustc_hash::FxHashMap;

use crate::{Error, FormatError};

#[derive(Default)]
pub(crate) struct Destinations {
    parents: FxHashMap<PathBuf, PathBuf>,
    entries: FxHashMap<PathBuf, Destination>,
    #[cfg(any(windows, target_os = "macos"))]
    names: FxHashMap<PathBuf, FileNames>,
}

enum Destination {
    File(PathBuf),
    Directory(PathBuf),
}

impl Destinations {
    /// Resolve symlinks below the scheme root, even if the last directories do
    /// not exist yet. Files that share a parent reuse the same resolution.
    fn resolve_parent(&mut self, parent: &Path) -> io::Result<PathBuf> {
        if let Some(resolved) = self.parents.get(parent) {
            return Ok(resolved.clone());
        }
        let mut ancestor = parent.to_owned();
        let mut missing = Vec::new();
        let mut resolved = loop {
            if let Some(resolved) = self.parents.get(&ancestor) {
                break resolved.clone();
            }
            match fs::canonicalize(&ancestor) {
                Ok(path) => break path,
                // A dangling link can become live as soon as the wheel's root files
                // are linked. Follow its target before appending the missing suffix.
                Err(err) if err.kind() == io::ErrorKind::NotFound && ancestor.is_symlink() => {
                    ancestor = ancestor.with_file_name(fs::read_link(&ancestor)?);
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    missing.push(ancestor.file_name().ok_or(err)?.to_owned());
                    ancestor.pop();
                }
                Err(err) => return Err(err),
            }
        };
        resolved.extend(missing.into_iter().rev());
        #[cfg(any(windows, target_os = "macos"))]
        let resolved = self.key(&resolved)?;
        self.parents.insert(parent.to_path_buf(), resolved.clone());
        Ok(resolved)
    }

    pub(crate) fn insert(
        &mut self,
        destination: &Path,
        source: &Path,
        directory: bool,
    ) -> Result<(), Error> {
        let Some((parent, name)) = destination.parent().zip(destination.file_name()) else {
            // The filesystem root can only be a directory.
            return Ok(());
        };
        let parent = self.resolve_parent(parent)?;
        #[cfg(any(windows, target_os = "macos"))]
        let name = self
            .names
            .entry(parent.clone())
            .or_default()
            .key(&parent, name)?;
        let path = parent.join(name);
        let required = if directory {
            path
        } else {
            match self.entries.entry(path) {
                Entry::Vacant(entry) => {
                    entry.insert(Destination::File(source.to_path_buf()));
                }
                Entry::Occupied(entry) => {
                    return Err(match entry.get() {
                        Destination::File(previous) => FormatError::DestinationCollision(
                            previous.clone(),
                            source.to_path_buf(),
                        ),
                        Destination::Directory(child) => FormatError::FileDirectoryConflict {
                            child: child.clone(),
                            file: source.to_path_buf(),
                        },
                    }
                    .into());
                }
            }
            parent
        };

        // Once a directory has been seen, all its ancestors have been registered too.
        for parent in required.ancestors() {
            match self.entries.entry(parent.to_path_buf()) {
                Entry::Vacant(entry) => {
                    entry.insert(Destination::Directory(source.to_path_buf()));
                }
                Entry::Occupied(entry) => match entry.get() {
                    Destination::File(file) => {
                        return Err(FormatError::FileDirectoryConflict {
                            child: source.to_path_buf(),
                            file: file.clone(),
                        }
                        .into());
                    }
                    Destination::Directory(_) => break,
                },
            }
        }
        Ok(())
    }

    // Compare directory names as well as leaves. Two absent directories that differ in
    // case may become the same directory when the wheel is installed.
    #[cfg(any(windows, target_os = "macos"))]
    fn key(&mut self, path: &Path) -> io::Result<PathBuf> {
        let mut key = PathBuf::new();
        for component in path.components() {
            if let Component::Normal(name) = component {
                let siblings = self.names.entry(key.clone()).or_default();
                key.push(siblings.key(&key, name)?);
            } else {
                key.push(component);
            }
        }
        Ok(key)
    }
}

/// Compare sibling names in memory when they are unambiguous. For case variants
/// and Unicode, use a private directory on the target filesystem.
#[cfg(any(windows, target_os = "macos"))]
#[derive(Default)]
struct FileNames {
    indexed: FxHashMap<OsString, OsString>,
    has_unicode: bool,
    probe: Option<tempfile::TempDir>,
}

#[cfg(any(windows, target_os = "macos"))]
impl FileNames {
    fn key(&mut self, parent: &Path, name: &OsStr) -> io::Result<OsString> {
        if let Some(directory) = &self.probe {
            return Self::probe(directory.path(), name);
        }

        let folded = name.to_ascii_lowercase();
        let ascii = name.as_encoded_bytes().is_ascii();
        if let Some(previous) = self.indexed.get(&folded) {
            if previous == name {
                return Ok(name.to_owned());
            }
        } else if self.indexed.is_empty() || (ascii && !self.has_unicode) {
            self.indexed.insert(folded, name.to_owned());
            self.has_unicode = !ascii;
            return Ok(name.to_owned());
        }

        // An uncreated directory inherits the comparison rules of its nearest
        // existing ancestor. Seed the probe with the spellings already in use.
        let existing = parent
            .ancestors()
            .find(|path| path.is_dir())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Missing destination directory")
            })?;
        let directory = tempfile::Builder::new()
            .prefix(".uv-destinations-")
            .tempdir_in(existing)?;
        for original in self.indexed.values() {
            Self::probe(directory.path(), original)?;
        }
        let key = Self::probe(directory.path(), name)?;
        self.probe = Some(directory);
        Ok(key)
    }

    /// Use the first spelling of each filename as its key.
    fn probe(directory: &Path, name: &OsStr) -> io::Result<OsString> {
        let path = directory.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(name.as_encoded_bytes())?;
                Ok(name.to_owned())
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                Ok(fs::read_to_string(path)?.into())
            }
            Err(err) => Err(err),
        }
    }
}
