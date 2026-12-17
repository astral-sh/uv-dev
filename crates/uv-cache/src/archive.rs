use std::convert::Infallible;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use walkdir::WalkDir;

/// A unique identifier for an archive (unzipped wheel) in the cache.
///
/// Note: for compatibility with the existing `archive-v0` bucket, this is a newtype
/// around a `String` instead of a newtype around `uv_fastid::Id`. In the future,
/// we may want to bump to `archive-v1` and switch to using `uv_fastid::Id` directly.
#[derive(Debug, Clone, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ArchiveId(String);

/// A unique identifier for a file stored in the archive file bucket.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ArchiveFileId(PathBuf);

impl Default for ArchiveId {
    fn default() -> Self {
        Self::new()
    }
}

impl ArchiveId {
    /// Generate a new unique identifier for an archive.
    pub(crate) fn new() -> Self {
        Self(uv_fastid::Id::secure().to_string())
    }

    /// Use a path-safe digest as the complete archive identifier.
    ///
    /// This does not generate or hash an identifier. Callers must ensure that the digest uniquely
    /// identifies the persisted directory contents.
    pub fn from_digest(digest: String) -> Self {
        Self(digest)
    }
}

impl ArchiveFileId {
    /// Identify a file object by a digest that includes its contents and executable status.
    pub fn from_digest(digest: &str) -> Self {
        let shard = digest.get(..2).unwrap_or(digest);
        Self(PathBuf::from(shard).join(digest))
    }
}

impl AsRef<Path> for ArchiveFileId {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for ArchiveId {
    fn as_ref(&self) -> &Path {
        self.0.as_ref()
    }
}

impl std::fmt::Display for ArchiveId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for ArchiveId {
    type Err = Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(s.to_string()))
    }
}

/// Restore missing entries in place so readers can keep using the rest of the archive.
pub(crate) fn repair_archive(source: &Path, archive: &Path) -> io::Result<()> {
    for entry in WalkDir::new(source).min_depth(1) {
        let entry = entry?;
        let relative = entry
            .path()
            .strip_prefix(source)
            .expect("entry is under source");
        let target = archive.join(relative);

        // Check parents before their children so a symlink in place of a directory stops the repair.
        match fs_err::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type() == entry.file_type() => continue,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Unexpected file type in cached archive at `{}`",
                        target.display()
                    ),
                ));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }

        let result = if entry.file_type().is_dir() {
            fs_err::create_dir(&target)
        } else {
            fs_err::rename(entry.path(), &target)
        };
        // Another writer may have restored this entry since we checked.
        if let Err(err) = result
            && !fs_err::symlink_metadata(&target)
                .is_ok_and(|metadata| metadata.file_type() == entry.file_type())
        {
            return Err(err);
        }
    }
    Ok(())
}
