use std::borrow::Cow;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::OnceLock;

use fs_err as fs;
use thiserror::Error;
use tracing::warn;

use uv_cache_info::CacheInfo;
use uv_cache_key::cache_digest;
use uv_distribution_filename::{EggInfoFilename, ExpandedTags};
use uv_fs::Simplified;
use uv_install_wheel::{WheelFile, read_verbatim_record};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::VerbatimUrl;
use uv_pypi_types::{DirectUrl, DirectUrlError, MetadataError, read_direct_url_json};
use uv_redacted::SafeUrl;

use crate::CachedDist;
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
    metadata_cache: OnceLock<uv_pypi_types::ResolutionMetadata>,
    tags_cache: OnceLock<Option<ExpandedTags>>,
}

/// An installation and its relationship to the selected distribution with the same name.
#[derive(Debug)]
pub struct InspectedDist {
    pub dist: InstalledDist,
    pub selection: Option<InstalledMatch>,
    pub module_discovery: crate::ModuleDiscovery,
}

/// The result of comparing an installation with a selected distribution.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum InstalledMatch {
    /// Only this installation matches all available attributes.
    Matched {
        #[cfg_attr(feature = "schemars", schemars(extend("uniqueItems" = true, "contains" = {"const": "name"})))]
        evidence: Vec<MatchEvidence>,
    },
    /// Multiple installed distributions match the selected package.
    Ambiguous,
    /// The installed version differs from the locked version.
    VersionMismatch,
    /// The recorded direct origin differs from the locked source.
    OriginMismatch,
}

/// An attribute compared when matching an installed distribution.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MatchEvidence {
    Name,
    Version,
    Origin,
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

#[derive(Clone, Hash, PartialEq, Eq)]
pub struct InstalledDirectUrlDist {
    pub name: PackageName,
    pub version: Version,
    pub origin: Box<InstalledOrigin>,
    pub editable: bool,
    pub path: Box<Path>,
    pub cache_info: Option<CacheInfo>,
    pub build_info: Option<BuildInfo>,
}

impl std::fmt::Debug for InstalledDirectUrlDist {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut fields = f.debug_struct("InstalledDirectUrlDist");
        // Cache info can contain absolute directory keys derived from the source.
        if let Some(declaration) = self.origin.url.redacted_path_url() {
            return fields.field("url", &declaration).finish_non_exhaustive();
        }
        fields
            .field("name", &self.name)
            .field("version", &self.version)
            .field("origin", &self.origin)
            .field("editable", &self.editable)
            .field("path", &self.path)
            .field("cache_info", &self.cache_info)
            .field("build_info", &self.build_info)
            .finish()
    }
}

/// An installed distribution's direct URL metadata and the location it identifies.
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct InstalledOrigin {
    pub metadata: DirectUrl,
    pub url: VerbatimUrl,
}

impl std::fmt::Debug for InstalledOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut origin = f.debug_struct("InstalledOrigin");
        if self.url.redacted_path_url().is_none() {
            origin.field("metadata", &self.metadata);
        }
        origin.field("url", &self.url).finish()
    }
}

/// Installer metadata stored in `uv_cache.json`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct InstalledCacheInfo<T> {
    /// Source properties used to determine whether the installation is fresh.
    #[serde(flatten)]
    cache_info: T,
    /// A protected declaration whose credential delimiters were lost in the
    /// local file path recorded by `direct_url.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_url: Option<InstalledFileUrl>,
}

/// Binds a saved label or reference to the path recorded in `direct_url.json`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct InstalledFileUrl {
    path_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
}

impl InstalledFileUrl {
    fn path_digest(url: &VerbatimUrl) -> String {
        cache_digest(&(url.host_str(), url.path()))
    }
}

impl<'a> InstalledCacheInfo<&'a CacheInfo> {
    /// Record the cache information and location of the wheel being installed.
    pub fn from_wheel(wheel: &'a CachedDist) -> Option<Self> {
        let (cache_info, url) = match wheel {
            CachedDist::Url(dist) => (&dist.cache_info, Some(&dist.url.verbatim)),
            CachedDist::Registry(dist) => (&dist.cache_info, None),
        };
        let path_label = url.and_then(VerbatimUrl::redacted_path_url);
        let file_url = url.and_then(|url| {
            let reference = url.file_url_reference();
            (reference.is_some() || path_label.is_some()).then(|| InstalledFileUrl {
                reference,
                path_digest: InstalledFileUrl::path_digest(url),
            })
        });
        if cache_info.is_empty() && file_url.is_none() {
            return None;
        }
        Some(Self {
            cache_info,
            path_label,
            file_url,
        })
    }
}

impl InstalledCacheInfo<CacheInfo> {
    fn restore(self, origin: Option<&mut InstalledOrigin>) -> Option<CacheInfo> {
        let cache_info = (!self.cache_info.is_empty()
            || (self.path_label.is_none() && self.file_url.is_none()))
        .then_some(self.cache_info);
        if let Some(origin) = origin
            && self.file_url.as_ref().is_none_or(|stored| {
                stored.path_digest == InstalledFileUrl::path_digest(&origin.url)
            })
        {
            if let Some(label) = self.path_label {
                origin.url.restore_path_label(&label);
            }
            if let Some(reference) = self.file_url.and_then(|stored| stored.reference) {
                origin.url = origin.url.clone().with_file_url_reference(Some(reference));
            }
        }
        cache_info
    }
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
            let stored = Self::read_cache_info(path)?;
            let build_info = Self::read_build_info(path)?;
            let mut origin = Self::read_direct_url(path)?;
            let cache_info = stored.and_then(|stored| stored.restore(origin.as_mut()));
            return if let Some(origin) = origin {
                Ok(Some(Self::from(InstalledDistKind::Url(
                    InstalledDirectUrlDist {
                        name,
                        version,
                        editable: matches!(&origin.metadata, DirectUrl::LocalDirectory { dir_info, .. } if dir_info.editable == Some(true)),
                        origin: Box::new(origin),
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
                Err(err) => {
                    warn!("Invalid `.egg-info` path: {err}");
                    return Ok(None);
                }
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
                let Some(egg_metadata) = read_metadata(&metadata_path) else {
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
                let Some(egg_metadata) = read_metadata(path) else {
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

            // Match pip, but note setuptools only puts absolute paths in `.egg-link` files.
            let target = path
                .parent()
                .ok_or_else(|| InstalledDistError::InvalidEggLinkPath(path.to_path_buf()))?
                .join(target);

            // Normalisation comes from `pkg_resources.to_filename`.
            let egg_info = target.join(file_stem.replace('-', "_") + ".egg-info");
            let url = SafeUrl::from_file_path(&target)
                .map_err(|()| InstalledDistError::InvalidEggLinkTarget(path.to_path_buf()))?;

            // Mildly unfortunate that we must read metadata to get the version.
            let metadata_path = egg_info.join("PKG-INFO");
            let Some(egg_metadata) = read_metadata(&metadata_path) else {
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
    fn read_direct_url(path: &Path) -> Result<Option<InstalledOrigin>, InstalledDistError> {
        let path = path.join("direct_url.json");
        let file = match fs_err::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        match read_direct_url_json(BufReader::new(file)) {
            Ok((metadata, url)) => Ok(Some(InstalledOrigin {
                metadata,
                url: VerbatimUrl::from_url(url),
            })),
            Err(DirectUrlError::Url(err)) => {
                warn!("Failed to parse direct URL: {err}");
                Ok(None)
            }
            Err(DirectUrlError::Json(err)) => Err(err.into()),
        }
    }

    /// Read the `uv_cache.json` file from a `.dist-info` directory.
    fn read_cache_info(
        path: &Path,
    ) -> Result<Option<InstalledCacheInfo<CacheInfo>>, InstalledDistError> {
        let path = path.join("uv_cache.json");
        let file = match fs_err::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        Ok(Some(serde_json::from_reader(BufReader::new(file))?))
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

    /// Read the `METADATA` file from a `.dist-info` directory.
    pub fn read_metadata(&self) -> Result<&uv_pypi_types::ResolutionMetadata, InstalledDistError> {
        if let Some(metadata) = self.metadata_cache.get() {
            return Ok(metadata);
        }

        let metadata = match &self.kind {
            InstalledDistKind::Registry(_) | InstalledDistKind::Url(_) => {
                let path = self.install_path().join("METADATA");
                let contents = fs::read(&path)?;
                // TODO(zanieb): Update this to use thiserror so we can unpack parse errors downstream
                uv_pypi_types::ResolutionMetadata::parse_metadata(&contents).map_err(|err| {
                    InstalledDistError::MetadataParse {
                        path: path.clone(),
                        err: Box::new(err),
                    }
                })?
            }
            InstalledDistKind::EggInfoFile(_)
            | InstalledDistKind::EggInfoDirectory(_)
            | InstalledDistKind::LegacyEditable(_) => {
                let path = match &self.kind {
                    InstalledDistKind::EggInfoFile(dist) => Cow::Borrowed(&*dist.path),
                    InstalledDistKind::EggInfoDirectory(dist) => {
                        Cow::Owned(dist.path.join("PKG-INFO"))
                    }
                    InstalledDistKind::LegacyEditable(dist) => {
                        Cow::Owned(dist.egg_info.join("PKG-INFO"))
                    }
                    _ => unreachable!(),
                };
                let contents = fs::read(path.as_ref())?;
                uv_pypi_types::ResolutionMetadata::parse_metadata(&contents).map_err(|err| {
                    InstalledDistError::PkgInfoParse {
                        path: path.to_path_buf(),
                        reason: legacy_metadata_failure(&err),
                    }
                })?
            }
        };

        let _ = self.metadata_cache.set(metadata);
        Ok(self.metadata_cache.get().expect("metadata should be set"))
    }

    /// Read the file paths as declared in the installed distribution's `RECORD`.
    pub fn read_record_paths(&self) -> Result<Vec<String>, InstalledDistError> {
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
            InstalledDistKind::Url(dist) => dist.editable.then_some(&dist.origin.url),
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
                matches!(dist.origin.metadata, DirectUrl::LocalDirectory { .. })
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
        InstalledVersion::Url(&self.origin.url, &self.version)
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

fn read_metadata(path: &Path) -> Option<uv_pypi_types::Metadata10> {
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(err) => {
            warn!("Failed to read metadata for {path:?}: {err}");
            return None;
        }
    };
    let metadata = match uv_pypi_types::Metadata10::parse_pkg_info(&content) {
        Ok(metadata) => metadata,
        Err(err) => {
            let reason = legacy_metadata_failure(&err);
            warn!(
                "Failed to parse metadata at `{}`: {reason}",
                path.user_display()
            );
            return None;
        }
    };

    Some(metadata)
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
