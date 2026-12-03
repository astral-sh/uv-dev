use std::borrow::Cow;
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::OnceLock;

use fs_err as fs;
use thiserror::Error;
use tracing::warn;

use uv_cache_info::CacheInfo;
use uv_distribution_filename::{EggInfoFilename, ExpandedTags};
use uv_fs::{PortablePath, Simplified};
use uv_install_wheel::{WheelFile, read_verbatim_record};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pypi_types::{
    DescriptiveMetadata, DirectUrl, DirectUrlError, MetadataError, ResolutionMetadata,
    read_direct_url_json,
};
use uv_redacted::SafeUrl;

use crate::{
    BuildInfo, DistributionMetadata, InstalledMetadata, InstalledVersion, Name, VersionOrUrlRef,
};

#[derive(Error, Debug)]
pub enum InstalledDistError {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    UrlParse(#[from] url::ParseError),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    EggInfoParse(#[from] uv_distribution_filename::EggInfoFilenameError),

    #[error(transparent)]
    VersionParse(#[from] uv_pep440::VersionParseError),

    #[error("Invalid `Version` field in installed metadata: `{}`", _0.user_display())]
    InvalidLegacyMetadataVersion(PathBuf),

    #[error(transparent)]
    PackageNameParse(#[from] uv_normalize::InvalidNameError),

    #[error(transparent)]
    WheelFileParse(#[from] uv_install_wheel::Error),

    #[error(transparent)]
    ExpandedTagParse(#[from] uv_distribution_filename::ExpandedTagError),

    #[error("Invalid `.egg-link` path: {}", _0.user_display())]
    InvalidEggLinkPath(PathBuf),

    #[error("Invalid `.egg-link` target: {}", _0.user_display())]
    InvalidEggLinkTarget(PathBuf),

    #[error("Failed to parse `METADATA` file: {}", path.user_display())]
    MetadataParse {
        path: PathBuf,
        #[source]
        err: Box<MetadataError>,
    },

    #[error("Failed to parse `PKG-INFO` file at `{}`: {reason}", path.user_display())]
    PkgInfoParse { path: PathBuf, reason: &'static str },
}

#[derive(Debug, Clone)]
pub struct InstalledDist {
    pub kind: InstalledDistKind,
    // Cache data that must be read from the `.dist-info` directory. These are safe to cache as
    // the `InstalledDist` is immutable after creation.
    metadata_cache: OnceLock<ResolutionMetadata>,
    tags_cache: OnceLock<Option<ExpandedTags>>,
}

impl From<InstalledDistKind> for InstalledDist {
    fn from(kind: InstalledDistKind) -> Self {
        Self {
            kind,
            metadata_cache: OnceLock::new(),
            tags_cache: OnceLock::new(),
        }
    }
}

impl std::hash::Hash for InstalledDist {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
    }
}

impl PartialEq for InstalledDist {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
    }
}

impl Eq for InstalledDist {}

/// A distribution installed in a Python environment.
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum InstalledDistKind {
    /// The distribution was derived from a registry, like `PyPI`.
    Registry(InstalledRegistryDist),
    /// The distribution was derived from an arbitrary URL.
    Url(InstalledDirectUrlDist),
    /// The distribution was derived from pre-existing `.egg-info` file (as installed by distutils).
    EggInfoFile(InstalledEggInfoFile),
    /// The distribution was derived from pre-existing `.egg-info` directory.
    EggInfoDirectory(InstalledEggInfoDirectory),
    /// The distribution was derived from an `.egg-link` pointer.
    LegacyEditable(InstalledLegacyEditable),
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct InstalledRegistryDist {
    pub name: PackageName,
    pub version: Version,
    pub path: Box<Path>,
    pub cache_info: Option<CacheInfo>,
    pub build_info: Option<BuildInfo>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct InstalledDirectUrlDist {
    pub name: PackageName,
    pub version: Version,
    pub direct_url: Box<DirectUrl>,
    pub url: SafeUrl,
    pub editable: bool,
    pub path: Box<Path>,
    pub cache_info: Option<CacheInfo>,
    pub build_info: Option<BuildInfo>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct InstalledEggInfoFile {
    pub name: PackageName,
    pub version: Version,
    pub path: Box<Path>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct InstalledEggInfoDirectory {
    pub name: PackageName,
    pub version: Version,
    pub path: Box<Path>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct InstalledLegacyEditable {
    pub name: PackageName,
    pub version: Version,
    pub egg_link: Box<Path>,
    pub target: Box<Path>,
    pub target_url: SafeUrl,
    pub egg_info: Box<Path>,
}

impl InstalledDist {
    /// Try to parse a distribution from a `.dist-info` directory name (like `django-5.0a1.dist-info`).
    ///
    /// See: <https://packaging.python.org/en/latest/specifications/recording-installed-packages/#recording-installed-packages>
    pub fn try_from_path(path: &Path) -> Result<Option<Self>, InstalledDistError> {
        // Ex) `cffi-1.16.0.dist-info`
        if path.extension().is_some_and(|ext| ext == "dist-info") {
            let Some(file_stem) = path.file_stem() else {
                return Ok(None);
            };
            let Some(file_stem) = file_stem.to_str() else {
                return Ok(None);
            };
            let Some((name, version)) = file_stem.split_once('-') else {
                return Ok(None);
            };

            let name = PackageName::from_str(name)?;
            let version = Version::from_str(version)?;
            let cache_info = Self::read_cache_info(path)?;
            let build_info = Self::read_build_info(path)?;

            return if let Some((direct_url, url)) = Self::read_direct_url(path)? {
                Ok(Some(Self::from(InstalledDistKind::Url(
                    InstalledDirectUrlDist {
                        name,
                        version,
                        editable: matches!(&direct_url, DirectUrl::LocalDirectory { dir_info, .. } if dir_info.editable == Some(true)),
                        direct_url: Box::new(direct_url),
                        url,
                        path: path.to_path_buf().into_boxed_path(),
                        cache_info,
                        build_info,
                    },
                ))))
            } else {
                Ok(Some(Self::from(InstalledDistKind::Registry(
                    InstalledRegistryDist {
                        name,
                        version,
                        path: path.to_path_buf().into_boxed_path(),
                        cache_info,
                        build_info,
                    },
                ))))
            };
        }

        // Ex) `zstandard-0.22.0-py3.12.egg-info` or `vtk-9.2.6.egg-info`
        if path.extension().is_some_and(|ext| ext == "egg-info") {
            let metadata = match fs_err::metadata(path) {
                Ok(metadata) => metadata,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    warn!("Invalid `.egg-info` path: {err}");
                    return Ok(None);
                }
                Err(err) => return Err(err.into()),
            };

            let Some(file_stem) = path.file_stem() else {
                return Ok(None);
            };
            let Some(file_stem) = file_stem.to_str() else {
                return Ok(None);
            };
            let file_name = EggInfoFilename::parse(file_stem)?;

            if let Some(version) = file_name.version {
                if metadata.is_dir() {
                    return Ok(Some(Self::from(InstalledDistKind::EggInfoDirectory(
                        InstalledEggInfoDirectory {
                            name: file_name.name,
                            version,
                            path: path.to_path_buf().into_boxed_path(),
                        },
                    ))));
                }

                if metadata.is_file() {
                    return Ok(Some(Self::from(InstalledDistKind::EggInfoFile(
                        InstalledEggInfoFile {
                            name: file_name.name,
                            version,
                            path: path.to_path_buf().into_boxed_path(),
                        },
                    ))));
                }
            }

            if metadata.is_dir() {
                let metadata_path = path.join("PKG-INFO");
                let Some(egg_metadata) = read_metadata(&metadata_path)? else {
                    return Ok(None);
                };
                return Ok(Some(Self::from(InstalledDistKind::EggInfoDirectory(
                    InstalledEggInfoDirectory {
                        name: file_name.name,
                        version: parse_legacy_metadata_version(
                            &metadata_path,
                            &egg_metadata.version,
                        )?,
                        path: path.to_path_buf().into_boxed_path(),
                    },
                ))));
            }

            if metadata.is_file() {
                let Some(egg_metadata) = read_metadata(path)? else {
                    return Ok(None);
                };
                return Ok(Some(Self::from(InstalledDistKind::EggInfoFile(
                    InstalledEggInfoFile {
                        name: file_name.name,
                        version: parse_legacy_metadata_version(path, &egg_metadata.version)?,
                        path: path.to_path_buf().into_boxed_path(),
                    },
                ))));
            }
        }

        // Ex) `zstandard.egg-link`
        if path.extension().is_some_and(|ext| ext == "egg-link") {
            let Some(file_stem) = path.file_stem() else {
                return Ok(None);
            };
            let Some(file_stem) = file_stem.to_str() else {
                return Ok(None);
            };

            // https://setuptools.pypa.io/en/latest/deprecated/python_eggs.html#egg-links
            // https://github.com/pypa/pip/blob/946f95d17431f645da8e2e0bf4054a72db5be766/src/pip/_internal/metadata/importlib/_envs.py#L86-L108
            let contents = fs::read_to_string(path)?;
            let Some(target) = contents.lines().find_map(|line| {
                let line = line.trim();
                if line.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(line))
                }
            }) else {
                warn!("Invalid `.egg-link` file: {path:?}");
                return Ok(None);
            };

            // An egg-link resolves its target from the directory containing the link.
            // The environment itself can be relative when selected with --target.
            let parent = path
                .parent()
                .ok_or_else(|| InstalledDistError::InvalidEggLinkPath(path.to_path_buf()))?;
            let target = std::path::absolute(parent.join(target))?;

            // Normalisation comes from `pkg_resources.to_filename`.
            let egg_info = target.join(file_stem.replace('-', "_") + ".egg-info");
            let url = SafeUrl::from_file_path(&target)
                .map_err(|()| InstalledDistError::InvalidEggLinkTarget(path.to_path_buf()))?;

            // Mildly unfortunate that we must read metadata to get the version.
            let metadata_path = egg_info.join("PKG-INFO");
            let Some(egg_metadata) = read_metadata(&metadata_path)? else {
                return Ok(None);
            };

            return Ok(Some(Self::from(InstalledDistKind::LegacyEditable(
                InstalledLegacyEditable {
                    name: egg_metadata.name,
                    version: parse_legacy_metadata_version(&metadata_path, &egg_metadata.version)?,
                    egg_link: path.to_path_buf().into_boxed_path(),
                    target: target.into_boxed_path(),
                    target_url: url,
                    egg_info: egg_info.into_boxed_path(),
                },
            ))));
        }

        Ok(None)
    }

    /// Return the [`Path`] at which the distribution is stored on-disk.
    pub fn install_path(&self) -> &Path {
        match &self.kind {
            InstalledDistKind::Registry(dist) => &dist.path,
            InstalledDistKind::Url(dist) => &dist.path,
            InstalledDistKind::EggInfoDirectory(dist) => &dist.path,
            InstalledDistKind::EggInfoFile(dist) => &dist.path,
            InstalledDistKind::LegacyEditable(dist) => &dist.egg_info,
        }
    }

    /// Return the [`Version`] of the distribution.
    pub fn version(&self) -> &Version {
        match &self.kind {
            InstalledDistKind::Registry(dist) => &dist.version,
            InstalledDistKind::Url(dist) => &dist.version,
            InstalledDistKind::EggInfoDirectory(dist) => &dist.version,
            InstalledDistKind::EggInfoFile(dist) => &dist.version,
            InstalledDistKind::LegacyEditable(dist) => &dist.version,
        }
    }

    /// Return the [`BuildInfo`] of the distribution, if any.
    pub fn build_info(&self) -> Option<&BuildInfo> {
        match &self.kind {
            InstalledDistKind::Registry(dist) => dist.build_info.as_ref(),
            InstalledDistKind::Url(dist) => dist.build_info.as_ref(),
            InstalledDistKind::EggInfoDirectory(..) => None,
            InstalledDistKind::EggInfoFile(..) => None,
            InstalledDistKind::LegacyEditable(..) => None,
        }
    }

    /// Read the `direct_url.json` file from a `.dist-info` directory.
    fn read_direct_url(path: &Path) -> Result<Option<(DirectUrl, SafeUrl)>, InstalledDistError> {
        let path = path.join("direct_url.json");
        let file = match fs_err::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        match read_direct_url_json(BufReader::new(file)) {
            Ok(direct_url) => Ok(Some(direct_url)),
            Err(DirectUrlError::Url(err)) => {
                warn!("Failed to parse direct URL: {err}");
                Ok(None)
            }
            Err(DirectUrlError::Json(err)) => Err(err.into()),
        }
    }

    /// Read the `uv_cache.json` file from a `.dist-info` directory.
    fn read_cache_info(path: &Path) -> Result<Option<CacheInfo>, InstalledDistError> {
        let path = path.join("uv_cache.json");
        let file = match fs_err::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let cache_info =
            serde_json::from_reader::<BufReader<fs_err::File>, CacheInfo>(BufReader::new(file))?;
        Ok(Some(cache_info))
    }

    /// Read the `uv_build.json` file from a `.dist-info` directory.
    fn read_build_info(path: &Path) -> Result<Option<BuildInfo>, InstalledDistError> {
        let path = path.join("uv_build.json");
        let file = match fs_err::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let build_info =
            serde_json::from_reader::<BufReader<fs_err::File>, BuildInfo>(BufReader::new(file))?;
        Ok(Some(build_info))
    }

    fn metadata_path(&self) -> Cow<'_, Path> {
        match &self.kind {
            InstalledDistKind::Registry(_) | InstalledDistKind::Url(_) => {
                Cow::Owned(self.install_path().join("METADATA"))
            }
            InstalledDistKind::EggInfoFile(dist) => Cow::Borrowed(&dist.path),
            InstalledDistKind::EggInfoDirectory(dist) => Cow::Owned(dist.path.join("PKG-INFO")),
            InstalledDistKind::LegacyEditable(dist) => Cow::Owned(dist.egg_info.join("PKG-INFO")),
        }
    }

    /// Read the resolution metadata of an installed distribution.
    pub fn read_metadata(&self) -> Result<&ResolutionMetadata, InstalledDistError> {
        if let Some(metadata) = self.metadata_cache.get() {
            return Ok(metadata);
        }
        let path = self.metadata_path();
        let contents = fs::read(&path)?;
        let metadata =
            ResolutionMetadata::parse_metadata(&contents).map_err(|err| match &self.kind {
                InstalledDistKind::Registry(_) | InstalledDistKind::Url(_) => {
                    InstalledDistError::MetadataParse {
                        path: path.into_owned(),
                        err: Box::new(err),
                    }
                }
                InstalledDistKind::EggInfoFile(_)
                | InstalledDistKind::EggInfoDirectory(_)
                | InstalledDistKind::LegacyEditable(_) => InstalledDistError::PkgInfoParse {
                    path: path.into_owned(),
                    reason: legacy_metadata_failure(&err),
                },
            })?;
        Ok(self.metadata_cache.get_or_init(|| metadata))
    }

    /// Read the descriptive fields and any usable resolution metadata in one pass.
    pub fn inspect_metadata(
        &self,
    ) -> Result<(DescriptiveMetadata, Option<&ResolutionMetadata>), InstalledDistError> {
        let content = fs::read(self.metadata_path())?;
        let (description, metadata) = DescriptiveMetadata::parse(&content);
        Ok((
            description,
            metadata.map(|metadata| self.metadata_cache.get_or_init(|| metadata)),
        ))
    }

    /// Read the file paths as declared in the installed distribution's `RECORD`.
    pub(crate) fn read_record_paths(&self) -> Result<Vec<String>, InstalledDistError> {
        let record = fs::File::open(self.install_path().join("RECORD"))?;
        read_verbatim_record(record)
            .map(|entry| Ok(entry?.path))
            .collect()
    }

    /// Return the supported wheel tags for the distribution from the `WHEEL` file, if available.
    pub fn read_tags(&self) -> Result<Option<&ExpandedTags>, InstalledDistError> {
        if let Some(tags) = self.tags_cache.get() {
            return Ok(tags.as_ref());
        }

        let path = match &self.kind {
            InstalledDistKind::Registry(dist) => &dist.path,
            InstalledDistKind::Url(dist) => &dist.path,
            InstalledDistKind::EggInfoFile(_) => return Ok(None),
            InstalledDistKind::EggInfoDirectory(_) => return Ok(None),
            InstalledDistKind::LegacyEditable(_) => return Ok(None),
        };

        // Read the `WHEEL` file.
        let contents = fs_err::read_to_string(path.join("WHEEL"))?;
        let wheel_file = WheelFile::parse(&contents)?;

        // Parse the tags.
        let tags = if let Some(tags) = wheel_file.tags() {
            Some(ExpandedTags::parse(tags.iter().map(String::as_str))?)
        } else {
            None
        };

        let _ = self.tags_cache.set(tags);
        Ok(self.tags_cache.get().expect("tags should be set").as_ref())
    }

    /// Read the file list declared by this distribution, if available.
    ///
    /// Relative paths are based at the parent of its metadata directory.
    pub fn read_file_list(&self) -> Result<Option<Vec<String>>, InstalledDistError> {
        let directory = match &self.kind {
            InstalledDistKind::EggInfoFile(_) => return Ok(None),
            InstalledDistKind::Registry(_)
            | InstalledDistKind::Url(_)
            | InstalledDistKind::EggInfoDirectory(_)
            | InstalledDistKind::LegacyEditable(_) => self.install_path(),
        };
        match self.read_record_paths() {
            Ok(paths) => return Ok(Some(paths)),
            Err(InstalledDistError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }

        let contents = match fs::read_to_string(directory.join("installed-files.txt")) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let symlink = fs::symlink_metadata(directory)?.is_symlink();
        let name = directory
            .file_name()
            .expect("metadata directory is not root");
        let paths = contents
            .split(['\n', '\r'])
            .filter(|entry| !entry.is_empty())
            .map(|entry| Self::legacy_file_path(Path::new(name), Path::new(entry), symlink))
            .collect();
        Ok(Some(paths))
    }

    /// Legacy entries start at the metadata directory, one level below the installation location.
    /// Cancel the first parent only for a regular directory. Other parents may traverse symlinks.
    fn legacy_file_path(metadata: &Path, entry: &Path, symlink: bool) -> String {
        if matches!(
            entry.components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        ) {
            return PortablePath::from(entry).to_string();
        }
        let entry = entry.strip_prefix(".").unwrap_or(entry);
        if !symlink && let Ok(entry) = entry.strip_prefix("..") {
            PortablePath::from(entry).to_string()
        } else if entry.as_os_str().is_empty() {
            PortablePath::from(metadata).to_string()
        } else {
            PortablePath::from(metadata.join(entry).as_path()).to_string()
        }
    }

    /// Return true if the distribution is editable.
    pub fn is_editable(&self) -> bool {
        matches!(
            &self.kind,
            InstalledDistKind::LegacyEditable(_)
                | InstalledDistKind::Url(InstalledDirectUrlDist { editable: true, .. })
        )
    }

    /// Return the [`SafeUrl`] of the distribution, if it is editable.
    pub fn as_editable(&self) -> Option<&SafeUrl> {
        match &self.kind {
            InstalledDistKind::Registry(_) => None,
            InstalledDistKind::Url(dist) => dist.editable.then_some(&dist.url),
            InstalledDistKind::EggInfoFile(_) => None,
            InstalledDistKind::EggInfoDirectory(_) => None,
            InstalledDistKind::LegacyEditable(dist) => Some(&dist.target_url),
        }
    }

    /// Return true if the distribution refers to a local file or directory.
    pub(crate) fn is_local(&self) -> bool {
        match &self.kind {
            InstalledDistKind::Registry(_) => false,
            InstalledDistKind::Url(dist) => {
                matches!(&*dist.direct_url, DirectUrl::LocalDirectory { .. })
            }
            InstalledDistKind::EggInfoFile(_) => false,
            InstalledDistKind::EggInfoDirectory(_) => false,
            InstalledDistKind::LegacyEditable(_) => true,
        }
    }
}

impl DistributionMetadata for InstalledDist {
    fn version_or_url(&self) -> VersionOrUrlRef<'_> {
        VersionOrUrlRef::Version(self.version())
    }
}

impl Name for InstalledRegistryDist {
    fn name(&self) -> &PackageName {
        &self.name
    }
}

impl Name for InstalledDirectUrlDist {
    fn name(&self) -> &PackageName {
        &self.name
    }
}

impl Name for InstalledEggInfoFile {
    fn name(&self) -> &PackageName {
        &self.name
    }
}

impl Name for InstalledEggInfoDirectory {
    fn name(&self) -> &PackageName {
        &self.name
    }
}

impl Name for InstalledLegacyEditable {
    fn name(&self) -> &PackageName {
        &self.name
    }
}

impl Name for InstalledDist {
    fn name(&self) -> &PackageName {
        match &self.kind {
            InstalledDistKind::Registry(dist) => dist.name(),
            InstalledDistKind::Url(dist) => dist.name(),
            InstalledDistKind::EggInfoDirectory(dist) => dist.name(),
            InstalledDistKind::EggInfoFile(dist) => dist.name(),
            InstalledDistKind::LegacyEditable(dist) => dist.name(),
        }
    }
}

impl InstalledMetadata for InstalledRegistryDist {
    fn installed_version(&self) -> InstalledVersion<'_> {
        InstalledVersion::Version(&self.version)
    }
}

impl InstalledMetadata for InstalledDirectUrlDist {
    fn installed_version(&self) -> InstalledVersion<'_> {
        InstalledVersion::Url(&self.url, &self.version)
    }
}

impl InstalledMetadata for InstalledEggInfoFile {
    fn installed_version(&self) -> InstalledVersion<'_> {
        InstalledVersion::Version(&self.version)
    }
}

impl InstalledMetadata for InstalledEggInfoDirectory {
    fn installed_version(&self) -> InstalledVersion<'_> {
        InstalledVersion::Version(&self.version)
    }
}

impl InstalledMetadata for InstalledLegacyEditable {
    fn installed_version(&self) -> InstalledVersion<'_> {
        InstalledVersion::Version(&self.version)
    }
}

impl InstalledMetadata for InstalledDist {
    fn installed_version(&self) -> InstalledVersion<'_> {
        match &self.kind {
            InstalledDistKind::Registry(dist) => dist.installed_version(),
            InstalledDistKind::Url(dist) => dist.installed_version(),
            InstalledDistKind::EggInfoFile(dist) => dist.installed_version(),
            InstalledDistKind::EggInfoDirectory(dist) => dist.installed_version(),
            InstalledDistKind::LegacyEditable(dist) => dist.installed_version(),
        }
    }
}

fn read_metadata(path: &Path) -> std::io::Result<Option<uv_pypi_types::Metadata10>> {
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            warn!("Failed to read metadata for {path:?}: {err}");
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    match uv_pypi_types::Metadata10::parse_pkg_info(&content) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(err) => {
            let reason = legacy_metadata_failure(&err);
            warn!(
                "Failed to parse metadata at `{}`: {reason}",
                path.user_display()
            );
            Ok(None)
        }
    }
}

/// Parser errors can reproduce arbitrary metadata field values.
fn legacy_metadata_failure(error: &MetadataError) -> &'static str {
    match error {
        MetadataError::FieldNotFound("Name") => "missing `Name` field",
        MetadataError::FieldNotFound("Version") => "missing `Version` field",
        MetadataError::InvalidName(_) => "invalid `Name` field",
        MetadataError::Pep440VersionError(_) => "invalid `Version` field",
        MetadataError::Pep440Error(_) => "invalid `Requires-Python` field",
        MetadataError::Pep508Error(_) => "invalid `Requires-Dist` field",
        _ => "invalid core metadata",
    }
}

/// Parse the legacy `Version` field without including its raw value in errors.
fn parse_legacy_metadata_version(
    path: &Path,
    version: &str,
) -> Result<Version, InstalledDistError> {
    Version::from_str(version)
        .map_err(|_| InstalledDistError::InvalidLegacyMetadataVersion(path.to_path_buf()))
}
