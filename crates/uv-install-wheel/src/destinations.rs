//! Index the paths a wheel will occupy after its data directories are moved.

use std::collections::hash_map::Entry;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use fs_err as fs;
use rustc_hash::FxHashMap;

use crate::{Error, FormatError};

#[derive(Default)]
pub(crate) struct Destinations {
    parents: FxHashMap<PathBuf, PathBuf>,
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
                Err(err) => return Err(err.into()),
            }
        };
        resolved.extend(missing.into_iter().rev());
        let resolved = self.key(&resolved)?;
        self.parents.insert(parent.to_path_buf(), resolved.clone());

        // Canonicalization hides the links that must remain in place to reach this
        // directory. Resolving the closest link's parent and target covers earlier
        // links in the path and intermediate links in a chain.
        if resolved != parent
            && let Some(link) = parent.ancestors().find(|path| path.is_symlink())
            && let Some((base, name)) = link.parent().zip(link.file_name())
        {
            let base = self.resolve_directory(base, source)?;
            let entry = self.key(&base.join(name))?;
            self.require_directory(&entry, source)?;
            let target = self.resolve_directory(&base.join(fs::read_link(link)?), source)?;
            self.require_directory(&target, source)?;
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

    // Compare directory names as well as leaves. Two absent directories that differ in
    // case may become the same directory when the wheel is installed.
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
