//! Local inputs to the source distribution builder.

use std::path::Path;

use uv_cache::{Cache, CacheBucket, CacheShard, WheelCache};
use uv_cache_info::CacheInfo;
use uv_distribution_filename::SourceDistExtension;
use uv_distribution_types::{
    BuildableSource, DirectorySourceUrl, ExpectedHashes, LocalDirectory, LocalFile,
};
use uv_redacted::SafeUrl;

use crate::error::Error;

/// A source tree whose install path resolved to a directory.
pub(super) struct LocalSourceTree<'a> {
    source: &'a BuildableSource<'a>,
    directory: LocalDirectory<&'a Path>,
    url: &'a SafeUrl,
    editable: Option<bool>,
}

impl<'a> LocalSourceTree<'a> {
    pub(super) fn new(
        source: &'a BuildableSource<'a>,
        resource: &DirectorySourceUrl<'a>,
        hashes: &ExpectedHashes<'_>,
    ) -> Result<Self, Error> {
        if !hashes.is_empty() {
            return Err(Error::HashesNotSupportedSourceTree(source.to_string()));
        }
        Ok(Self {
            source,
            directory: LocalDirectory::new(resource.install_path, resource.url)?,
            url: resource.url,
            editable: resource.editable,
        })
    }

    pub(super) fn source(&self) -> &BuildableSource<'a> {
        self.source
    }

    pub(super) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(super) fn editable(&self) -> Option<bool> {
        self.editable
    }

    pub(super) fn cache_shard(&self, cache: &Cache) -> CacheShard {
        let wheel_cache = if self.editable().unwrap_or(false) {
            WheelCache::Editable(self.url)
        } else {
            WheelCache::Path(self.url)
        };
        cache.shard(CacheBucket::SourceDistributions, wheel_cache.root())
    }
}

/// A source archive whose path resolved to a regular file.
pub(super) struct LocalSourceArchive<'a> {
    file: LocalFile<&'a Path>,
    ext: SourceDistExtension,
}

impl<'a> LocalSourceArchive<'a> {
    pub(super) fn new(
        path: &'a Path,
        url: &SafeUrl,
        ext: SourceDistExtension,
    ) -> Result<Self, Error> {
        Ok(Self {
            file: LocalFile::new(path, url)?,
            ext,
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.file.path()
    }

    pub(super) fn ext(&self) -> SourceDistExtension {
        self.ext
    }

    pub(super) fn cache_info(&self) -> CacheInfo {
        CacheInfo::from_timestamp(self.file.timestamp())
    }
}
