//! Index the paths a wheel will occupy after its data directories are moved.

use std::collections::hash_map::Entry;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use fs_err as fs;
use rustc_hash::FxHashMap;

use crate::{Error, FormatError};

#[derive(Default)]
pub(crate) struct Destinations {
    parents: FxHashMap<PathBuf, Option<PathBuf>>,
    entries: FxHashMap<PathBuf, Destination>,
    names: FxHashMap<PathBuf, FileNames>,
}

enum Destination {
    File(PathBuf),
    Directory(PathBuf),
}

impl Destinations {
    /// Resolve directory symlinks, including those above the scheme root.
    /// Files that share a parent reuse the same resolution.
    fn resolve_directory(&mut self, parent: &Path, source: &Path) -> Result<PathBuf, Error> {
        let mut pending = Vec::new();
        let mut ancestor = parent;
        let mut resolved = loop {
            if let Some(directory) = self.parents.get(ancestor) {
                break directory.clone().ok_or_else(|| {
                    io::Error::other(format!("Symlink loop at `{}`", ancestor.display()))
                })?;
            }
            let Some(base) = ancestor.parent() else {
                break fs::canonicalize(ancestor)?;
            };
            pending.push(ancestor);
            ancestor = base;
        };

        // Check the complete path for permission errors and the filesystem's symlink
        // traversal limit. A wheel can supply missing directories during installation.
        if !pending.is_empty()
            && let Err(err) = fs::metadata(parent)
            && !matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            )
        {
            return Err(err.into());
        }

        // A dangling link can become live when uv links the wheel's root files.
        // Walk its target in order, including components that don't exist yet.
        for path in pending.into_iter().rev() {
            if let Some(name) = path.file_name() {
                let name = self
                    .names
                    .entry(resolved.clone())
                    .or_default()
                    .key(&resolved, name)?;
                resolved.push(name);
                if resolved.is_symlink() {
                    self.require_directory(&resolved, source)?;
                    let target = resolved.with_file_name(fs::read_link(&resolved)?);
                    // Reaching this link again before its target resolves indicates a cycle.
                    self.parents.insert(path.to_path_buf(), None);
                    resolved = self.resolve_directory(&target, source)?;
                }
            } else if path.ends_with("..") {
                // Traversing `new/../real` still requires `new` to be a directory.
                self.require_directory(&resolved, source)?;
                resolved.pop();
            }
            self.parents
                .insert(path.to_path_buf(), Some(resolved.clone()));
        }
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
        let parent = self.resolve_directory(parent, source)?;
        let name = self
            .names
            .entry(parent.clone())
            .or_default()
            .key(&parent, name)?;
        let path = parent.join(name);
        if directory {
            // A directory symlink requires both the link and its target to remain
            // usable as directories, even if the wheel adds no files beneath it.
            let resolved = self.resolve_directory(destination, source)?;
            if resolved != path {
                self.require_directory(&resolved, source)?;
            }
            return self.require_directory(&path, source);
        }

        match self.entries.entry(path) {
            Entry::Vacant(entry) => {
                entry.insert(Destination::File(source.to_path_buf()));
            }
            Entry::Occupied(entry) => {
                return Err(match entry.get() {
                    Destination::File(previous) => {
                        FormatError::DestinationCollision(previous.clone(), source.to_path_buf())
                    }
                    Destination::Directory(child) => FormatError::FileDirectoryConflict {
                        child: child.clone(),
                        file: source.to_path_buf(),
                    },
                }
                .into());
            }
        }
        self.require_directory(&parent, source)
    }

    fn require_directory(&mut self, directory: &Path, source: &Path) -> Result<(), Error> {
        // Once a directory has been seen, all its ancestors have been registered too.
        for parent in directory.ancestors() {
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
}

/// Compare unambiguous ASCII names in memory. For case variants and Unicode,
/// use existing directory entries when possible and probe the filesystem for new names.
#[derive(Default)]
struct FileNames {
    indexed: FxHashMap<OsString, OsString>,
    existing: FxHashMap<EntryId, OsString>,
    has_unicode: bool,
    probe: Option<tempfile::TempDir>,
}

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
        } else if self.existing.is_empty()
            && (self.indexed.is_empty() || (ascii && !self.has_unicode))
        {
            self.indexed.insert(folded, name.to_owned());
            self.has_unicode = !ascii;
            return Ok(name.to_owned());
        }

        // A writable directory can have a read-only parent. Use filesystem identities
        // to compare existing entries without creating a probe in the parent.
        if let Some(id) = entry_id(&parent.join(name)) {
            if self.existing.is_empty() {
                for original in self.indexed.values() {
                    if let Some(id) = entry_id(&parent.join(original)) {
                        self.existing.insert(id, original.clone());
                    }
                }
            }
            return Ok(self
                .existing
                .entry(id)
                .or_insert_with(|| name.to_owned())
                .clone());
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
        for original in self.indexed.values().chain(self.existing.values()) {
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

#[cfg(unix)]
type EntryId = (u64, u64);

/// A rename replaces a symlink itself, so use the link's inode. Hard links share
/// an inode across distinct names, so leave those names to the filesystem probe.
#[cfg(unix)]
fn entry_id(path: &Path) -> Option<EntryId> {
    let metadata = path.symlink_metadata().ok()?;
    (metadata.is_dir() || metadata.nlink() == 1).then_some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
type EntryId = PathBuf;

#[cfg(not(unix))]
fn entry_id(path: &Path) -> Option<EntryId> {
    // Canonicalizing the final component of a symlink would identify its target.
    if path.is_symlink() {
        return None;
    }
    path.canonicalize().ok()
}
