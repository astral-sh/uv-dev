//! Local distribution paths checked at construction. Lookups follow symlinks.

use std::fs::Metadata;
use std::io::ErrorKind;
use std::path::{self, Path, PathBuf};

use uv_cache_info::Timestamp;
use uv_fs::normalize_absolute_path;
use uv_pep508::VerbatimUrl;
use uv_redacted::SafeUrl;

use crate::Error;

/// A file URL and the regular file at its normalized installation path.
#[derive(Debug)]
pub struct LocalFileUrl {
    file: LocalFile<PathBuf>,
    url: VerbatimUrl,
}

impl LocalFileUrl {
    pub fn new(path: &Path, url: VerbatimUrl) -> Result<Self, Error> {
        let path = normalize_absolute_path(&path::absolute(path)?)?;
        let file = LocalFile::new(path, &url)?;
        Ok(Self { file, url })
    }

    pub(super) fn into_parts(self) -> (PathBuf, VerbatimUrl) {
        (self.file.path, self.url)
    }
}

/// A file URL and the directory at its normalized installation path.
#[derive(Debug)]
pub struct LocalDirectoryUrl {
    directory: LocalDirectory<PathBuf>,
    url: VerbatimUrl,
}

impl LocalDirectoryUrl {
    pub fn new(path: &Path, url: VerbatimUrl) -> Result<Self, Error> {
        let path = normalize_absolute_path(&path::absolute(path)?)?;
        let directory = LocalDirectory::new(path, &url)?;
        Ok(Self { directory, url })
    }

    pub(super) fn into_parts(self) -> (PathBuf, VerbatimUrl) {
        (self.directory.0, self.url)
    }
}

/// A regular file and its metadata from the same lookup.
#[derive(Debug)]
pub struct LocalFile<P> {
    path: P,
    metadata: Metadata,
}

impl<P: AsRef<Path>> LocalFile<P> {
    pub fn new(path: P, url: &SafeUrl) -> Result<Self, Error> {
        let metadata = metadata(path.as_ref(), url)?;
        if !metadata.is_file() {
            return Err(Error::NotFound(url.clone()));
        }
        Ok(Self { path, metadata })
    }

    pub fn path(&self) -> &Path {
        self.path.as_ref()
    }

    pub fn timestamp(&self) -> Timestamp {
        Timestamp::from_metadata(&self.metadata)
    }
}

/// A path that resolved to a directory.
#[derive(Debug)]
pub struct LocalDirectory<P>(P);

impl<P: AsRef<Path>> LocalDirectory<P> {
    pub fn new(path: P, url: &SafeUrl) -> Result<Self, Error> {
        if !metadata(path.as_ref(), url)?.is_dir() {
            return Err(Error::NotFound(url.clone()));
        }
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        self.0.as_ref()
    }
}

fn metadata(path: &Path, url: &SafeUrl) -> Result<Metadata, Error> {
    fs_err::metadata(path).map_err(|err| match err.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Error::NotFound(url.clone()),
        _ => Error::SourceRead(err),
    })
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use uv_pep508::VerbatimUrl;

    use super::{Error, LocalDirectoryUrl, LocalFileUrl};

    /// The path's kind can change after parsing the requirement.
    #[test]
    fn local_url_requires_expected_kind() -> Result<(), Box<dyn std::error::Error>> {
        let directory = std::env::current_dir()?;
        let url = VerbatimUrl::from_absolute_path(&directory)?;
        assert_matches!(LocalFileUrl::new(&directory, url), Err(Error::NotFound(_)));

        let file = std::env::current_exe()?;
        let url = VerbatimUrl::from_absolute_path(&file)?;
        assert_matches!(LocalDirectoryUrl::new(&file, url), Err(Error::NotFound(_)));
        Ok(())
    }
}
