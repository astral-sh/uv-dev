use std::io;
use std::path::{Path, PathBuf};

use uv_cache_key::{CanonicalUrl, cache_digest};
use uv_distribution_types::IndexUrl;
use uv_redacted::SafeUrl;

/// Cache wheels and their metadata, both from remote wheels and built from source distributions.
#[derive(Debug, Clone)]
pub enum WheelCache<'a> {
    /// Either PyPI or an alternative index, which we key by index URL.
    Index(&'a IndexUrl),
    /// A direct URL dependency, which we key by URL.
    Url(&'a SafeUrl),
    /// A path dependency, which we key by URL.
    Path(&'a SafeUrl),
    /// An editable dependency, which we key by URL.
    Editable(&'a SafeUrl),
    /// A Git dependency, keyed by the source URL (including subdirectory and LFS options) and
    /// the resolved SHA.
    ///
    /// Git dependencies provide source distributions. This variant caches the wheels built from them.
    Git(&'a SafeUrl, &'a str),
}

impl WheelCache<'_> {
    /// The root directory for a cache bucket.
    pub fn root(&self) -> PathBuf {
        match self {
            Self::Index(IndexUrl::Pypi(_)) => WheelCacheKind::Pypi.root(),
            Self::Index(url) => WheelCacheKind::Index
                .root()
                .join(cache_digest(&CanonicalUrl::new(url.url().clone()))),
            Self::Url(url) => WheelCacheKind::Url
                .root()
                .join(cache_digest(&CanonicalUrl::new((*url).clone()))),
            Self::Path(url) => WheelCacheKind::Path
                .root()
                .join(cache_digest(&CanonicalUrl::new((*url).clone()))),
            Self::Editable(url) => WheelCacheKind::Editable
                .root()
                .join(cache_digest(&CanonicalUrl::new((*url).clone()))),
            Self::Git(url, sha) => WheelCacheKind::Git
                .root()
                .join(cache_digest(&CanonicalUrl::for_git_source((*url).clone())))
                .join(sha),
        }
    }

    /// A subdirectory in a bucket for wheels for a specific package.
    pub fn wheel_dir(&self, package_name: impl AsRef<Path>) -> PathBuf {
        self.root().join(package_name)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum WheelCacheKind {
    /// A cache of data from PyPI.
    Pypi,
    /// A cache of data from an alternative index.
    Index,
    /// A cache of data from an arbitrary URL.
    Url,
    /// A cache of data from a local path.
    Path,
    /// A cache of data from an editable URL.
    Editable,
    /// A cache of data from a Git repository.
    Git,
}

impl WheelCacheKind {
    fn to_str(self) -> &'static str {
        match self {
            Self::Pypi => "pypi",
            Self::Index => "index",
            Self::Url => "url",
            Self::Path => "path",
            Self::Editable => "editable",
            Self::Git => "git",
        }
    }

    fn root(self) -> PathBuf {
        Path::new(self.to_str()).to_path_buf()
    }
}

impl AsRef<Path> for WheelCacheKind {
    fn as_ref(&self) -> &Path {
        self.to_str().as_ref()
    }
}

/// Check the files needed to install a cached wheel without walking its full contents.
/// uv generates `RECORD` before caching the wheel if the original archive omitted it.
pub(crate) fn has_required_metadata(dist_info: &Path) -> io::Result<bool> {
    for name in ["WHEEL", "METADATA", "RECORD"] {
        match fs_err::symlink_metadata(dist_info.join(name)) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Ok(false),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use uv_redacted::SafeUrlError;

    use super::*;

    #[test]
    fn cached_wheel_requires_all_metadata_files() -> io::Result<()> {
        let dist_info = tempfile::tempdir()?;
        let path = dist_info.path();
        fs_err::write(path.join("WHEEL"), "")?;
        fs_err::write(path.join("METADATA"), "")?;
        fs_err::write(path.join("RECORD"), "")?;
        assert!(has_required_metadata(path)?);

        for name in ["WHEEL", "METADATA", "RECORD"] {
            fs_err::remove_file(path.join(name))?;
            assert!(!has_required_metadata(path)?, "missing `{name}`");
            fs_err::write(path.join(name), "")?;
        }
        Ok(())
    }

    #[test]
    fn direct_wheel_cache_paths_preserve_http_path_spelling() -> Result<(), SafeUrlError> {
        let plain =
            SafeUrl::parse("https://example.com/artifacts@channel/example-1.0-py3-none-any.whl")?;
        let suffixed = SafeUrl::parse(
            "https://example.com/artifacts.git@channel/example-1.0-py3-none-any.whl",
        )?;
        let plain_root = WheelCache::Url(&plain).root();
        let suffixed_root = WheelCache::Url(&suffixed).root();
        assert_ne!(plain_root, suffixed_root);

        let escaped_at = SafeUrl::parse(
            "https://example.com/artifacts.git%40channel/example-1.0-py3-none-any.whl",
        )?;
        let escaped_dot = SafeUrl::parse(
            "https://example.com/artifacts%2Egit@channel/example-1.0-py3-none-any.whl",
        )?;
        assert_ne!(WheelCache::Url(&escaped_at).root(), suffixed_root);
        assert_ne!(WheelCache::Url(&escaped_dot).root(), suffixed_root);
        Ok(())
    }
}
