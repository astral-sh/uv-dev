use std::borrow::Cow;
use std::fmt::{Display, Formatter};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use thiserror::Error;
use uv_cache_key::{CacheKey, CacheKeyHasher};
use uv_distribution_filename::DistExtension;
use uv_errors::{SourceAnnotation, SourceFile, SourceSnippet};
use uv_fs::{PortablePath, PortablePathBuf, normalize_path, try_relative_to_if};
use uv_git_types::{GitLfs, GitOid, GitReference, GitUrl, GitUrlParseError, OidParseError};
use uv_normalize::{ExtraName, GroupName, PackageName};
use uv_pep440::VersionSpecifiers;
use uv_pep508::{
    MarkerEnvironment, MarkerTree, RequirementOrigin, VerbatimUrl, VersionOrUrl, marker,
};
use uv_redacted::policy::{Raw, Stripped};
use uv_redacted::{SafeUrl, SafeUrlError};

use crate::{IndexMetadata, IndexUrl};

use uv_pypi_types::{
    ConflictItem, HashError, Hashes, ParsedArchiveUrl, ParsedDirectoryUrl, ParsedGitDirectoryUrl,
    ParsedGitPathUrl, ParsedPathUrl, ParsedUrl, ParsedUrlError, VerbatimParsedUrl,
};

#[derive(Debug, Error)]
enum RequirementError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    VerbatimUrlError(#[from] uv_pep508::VerbatimUrlError),
    #[error(transparent)]
    ParsedUrlError(#[from] ParsedUrlError),
    #[error(transparent)]
    UrlParseError(#[from] SafeUrlError),
    #[error(transparent)]
    OidParseError(#[from] OidParseError),
    #[error(transparent)]
    GitUrlParse(#[from] GitUrlParseError),
}

/// A representation of dependency on a package, an extension over a PEP 508's requirement.
///
/// The main change is using [`RequirementSource`] to represent all supported package sources over
/// [`VersionOrUrl`], which collapses all URL sources into a single stringly type.
///
/// Additionally, this requirement type makes room for dependency groups, which lack a standardized
/// representation in PEP 508. In the context of this type, extras and groups are assumed to be
/// mutually exclusive, in that if `extras` is non-empty, `groups` must be empty and vice versa.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Requirement {
    pub name: PackageName,
    #[serde(skip_serializing_if = "<[ExtraName]>::is_empty", default)]
    pub extras: Box<[ExtraName]>,
    #[serde(skip_serializing_if = "<[GroupName]>::is_empty", default)]
    pub groups: Box<[GroupName]>,
    #[serde(
        skip_serializing_if = "marker::ser::is_empty",
        serialize_with = "marker::ser::serialize",
        deserialize_with = "MarkerTree::deserialize_dependency",
        default
    )]
    pub marker: MarkerTree,
    #[serde(flatten)]
    pub source: RequirementSource,
    #[serde(skip)]
    pub scope: RequirementScope,
    #[serde(skip)]
    pub origin: Option<RequirementOrigin>,
    /// An exact authored occurrence, used only for diagnostics.
    ///
    /// This is not part of requirement equality, ordering, hashing, serialization, or cache keys.
    #[serde(skip)]
    pub provenance: Option<RequirementProvenance>,
}

/// An exact source occurrence whose identity is independent of requirement semantics.
///
/// Requirements are cloned during marker transformations and resolution. Sharing the occurrence
/// keeps those clones cheap without making source text part of a resolver or cache key.
#[derive(Clone, Debug)]
pub struct RequirementProvenance {
    occurrence: Arc<RequirementOccurrence>,
    show_source: bool,
}

#[derive(Debug)]
struct RequirementOccurrence {
    source: SourceFile,
    span: Range<usize>,
}

impl RequirementProvenance {
    /// Does this declaration, by itself, select an empty version range?
    pub fn is_contradiction(specifiers: &VersionSpecifiers) -> bool {
        if specifiers.is_empty() {
            return false;
        }
        let versions = version_ranges::Ranges::<uv_pep440::Version>::from(specifiers.clone());
        uv_pep440::canonicalize_version_ranges(&versions)
            .unwrap_or(versions)
            .is_empty()
    }

    /// Retain a location in the exact decoded source used by a requirement parser.
    ///
    /// Source text is hidden until the producer has checked that the complete annotated lines
    /// are safe to display.
    pub fn new(source: SourceFile, span: Range<usize>) -> Self {
        Self {
            occurrence: Arc::new(RequirementOccurrence { source, span }),
            show_source: false,
        }
    }

    /// Allow the validated source lines to be displayed.
    #[must_use]
    pub fn with_source_text(mut self) -> Self {
        self.show_source = true;
        self
    }

    /// Combine two witnesses only when they identify the same exact authored occurrence.
    ///
    /// Clones retain an opaque occurrence identity. Independently parsed requirements are not
    /// assumed to share an occurrence, even if their display-safe source names and text match.
    /// The stricter visibility policy wins.
    pub fn unambiguous_with(&self, other: &Self) -> Option<Self> {
        Arc::ptr_eq(&self.occurrence, &other.occurrence).then(|| Self {
            occurrence: self.occurrence.clone(),
            show_source: self.show_source && other.show_source,
        })
    }

    /// Render this occurrence with a label chosen by the error that cites it.
    pub fn snippet(&self, label: impl Into<Cow<'static, str>>) -> SourceSnippet<'static> {
        let snippet = SourceSnippet::new(self.occurrence.source.clone()).with_annotation(
            SourceAnnotation::primary(self.occurrence.span.clone()).with_label(label),
        );
        if self.show_source {
            snippet
        } else {
            snippet.without_source_text()
        }
    }
}

impl std::fmt::Debug for Requirement {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let Self {
            name,
            extras,
            groups,
            marker,
            source,
            scope,
            origin,
            provenance: _,
        } = self;
        formatter
            .debug_struct("Requirement")
            .field("name", name)
            .field("extras", extras)
            .field("groups", groups)
            .field("marker", marker)
            .field("source", source)
            .field("scope", scope)
            .field("origin", origin)
            .finish()
    }
}

/// Whether a requirement is global or belongs to a package's dependency group.
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, PartialOrd, Ord)]
pub enum RequirementScope {
    #[default]
    Global,
    Group {
        package: PackageName,
        group: GroupName,
    },
}

impl RequirementScope {
    /// Return the conflict item whose activation makes this requirement visible.
    pub fn conflict_item(&self) -> Option<ConflictItem> {
        match self {
            Self::Global => None,
            Self::Group { package, group } => {
                Some(ConflictItem::from((package.clone(), group.clone())))
            }
        }
    }
}

impl Requirement {
    /// Lower the file URL declarations in a set of PEP 508 requirements.
    pub fn file_requirements<'a>(
        requirements: impl Iterator<Item = Cow<'a, uv_pep508::Requirement<VerbatimParsedUrl>>>,
    ) -> impl Iterator<Item = Self> {
        requirements
            .filter(|requirement| {
                let Some(VersionOrUrl::Url(url)) = &requirement.version_or_url else {
                    return false;
                };
                url.verbatim.scheme() == "file"
            })
            .map(|requirement| Self::from(requirement.into_owned()))
    }

    /// Returns whether the markers apply for the given environment.
    ///
    /// When `env` is `None`, this specifically evaluates all marker
    /// expressions based on the environment to `true`. That is, this provides
    /// environment independent marker evaluation.
    pub fn evaluate_markers(&self, env: Option<&MarkerEnvironment>, extras: &[ExtraName]) -> bool {
        self.marker.evaluate_optional_environment(env, extras)
    }

    /// Convert to a [`Requirement`] with a relative path based on the given root.
    pub fn relative_to(self, path: &Path) -> Result<Self, io::Error> {
        Ok(Self {
            source: self.source.relative_to(path)?,
            ..self
        })
    }

    /// Convert to a [`Requirement`] with an absolute path based on the given root.
    #[must_use]
    pub(crate) fn into_absolute(self, path: &Path) -> Self {
        Self {
            source: self.source.into_absolute(path),
            ..self
        }
    }

    /// Set whether this requirement's local source should be represented by a relative path.
    ///
    /// When `false`, preserve the original input's path preference. Non-local sources are unchanged.
    pub fn set_force_relative(&mut self, force_relative: bool) {
        if let RequirementSource::Path { url, .. } | RequirementSource::Directory { url, .. } =
            &mut self.source
            && url.force_relative() != force_relative
        {
            *url = url.clone().with_force_relative(force_relative);
        }
    }

    /// Return the hashes of the requirement, as specified in the URL fragment.
    pub fn hashes(&self) -> Result<Option<Hashes>, HashError> {
        let (RequirementSource::Url { ref url, .. } | RequirementSource::Path { ref url, .. }) =
            self.source
        else {
            return Ok(None);
        };
        let Some(fragment) = url.fragment() else {
            return Ok(None);
        };
        Hashes::parse_url_fragment(fragment)
    }

    /// Set the source file containing the requirement.
    #[must_use]
    pub fn with_origin(self, origin: RequirementOrigin) -> Self {
        Self {
            origin: Some(origin),
            ..self
        }
    }
}

impl std::hash::Hash for Requirement {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let Self {
            name,
            extras,
            groups,
            marker,
            source,
            scope,
            origin: _,
            provenance: _,
        } = self;
        name.hash(state);
        extras.hash(state);
        groups.hash(state);
        marker.hash(state);
        source.hash(state);
        scope.hash(state);
    }
}

impl PartialEq for Requirement {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            name,
            extras,
            groups,
            marker,
            source,
            scope,
            origin: _,
            provenance: _,
        } = self;
        let Self {
            name: other_name,
            extras: other_extras,
            groups: other_groups,
            marker: other_marker,
            source: other_source,
            scope: other_scope,
            origin: _,
            provenance: _,
        } = other;
        name == other_name
            && extras == other_extras
            && groups == other_groups
            && marker == other_marker
            && source == other_source
            && scope == other_scope
    }
}

impl Eq for Requirement {}

impl Ord for Requirement {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let Self {
            name,
            extras,
            groups,
            marker,
            source,
            scope,
            origin: _,
            provenance: _,
        } = self;
        let Self {
            name: other_name,
            extras: other_extras,
            groups: other_groups,
            marker: other_marker,
            source: other_source,
            scope: other_scope,
            origin: _,
            provenance: _,
        } = other;
        name.cmp(other_name)
            .then_with(|| extras.cmp(other_extras))
            .then_with(|| groups.cmp(other_groups))
            .then_with(|| marker.cmp(other_marker))
            .then_with(|| source.cmp(other_source))
            .then_with(|| scope.cmp(other_scope))
    }
}

impl PartialOrd for Requirement {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl From<Requirement> for uv_pep508::Requirement<VerbatimUrl> {
    /// Convert a [`Requirement`] to a [`uv_pep508::Requirement`].
    fn from(requirement: Requirement) -> Self {
        Self {
            name: requirement.name,
            extras: requirement.extras,
            marker: requirement.marker,
            origin: requirement.origin,
            version_or_url: match requirement.source {
                RequirementSource::Registry { specifier, .. } => {
                    Some(VersionOrUrl::VersionSpecifier(specifier))
                }
                RequirementSource::Url { url, .. }
                | RequirementSource::GitPath { url, .. }
                | RequirementSource::GitDirectory { url, .. }
                | RequirementSource::Path { url, .. }
                | RequirementSource::Directory { url, .. } => Some(VersionOrUrl::Url(url)),
            },
        }
    }
}

impl From<Requirement> for uv_pep508::Requirement<VerbatimParsedUrl> {
    /// Convert a [`Requirement`] to a [`uv_pep508::Requirement`].
    fn from(requirement: Requirement) -> Self {
        Self {
            name: requirement.name,
            extras: requirement.extras,
            marker: requirement.marker,
            origin: requirement.origin,
            version_or_url: match requirement.source {
                RequirementSource::Registry { specifier, .. } => {
                    Some(VersionOrUrl::VersionSpecifier(specifier))
                }
                RequirementSource::Url {
                    location,
                    subdirectory,
                    ext,
                    url,
                } => Some(VersionOrUrl::Url(VerbatimParsedUrl {
                    parsed_url: ParsedUrl::Archive(ParsedArchiveUrl {
                        url: location.into_url(),
                        subdirectory,
                        ext,
                    }),
                    verbatim: url,
                })),
                RequirementSource::GitDirectory {
                    git,
                    subdirectory,
                    url,
                } => Some(VersionOrUrl::Url(VerbatimParsedUrl {
                    parsed_url: ParsedUrl::GitDirectory(ParsedGitDirectoryUrl {
                        url: git,
                        subdirectory,
                    }),
                    verbatim: url,
                })),
                RequirementSource::GitPath {
                    git,
                    install_path,
                    ext,
                    url,
                } => Some(VersionOrUrl::Url(VerbatimParsedUrl {
                    parsed_url: ParsedUrl::GitPath(ParsedGitPathUrl {
                        url: git,
                        install_path,
                        ext,
                    }),
                    verbatim: url,
                })),
                RequirementSource::Path {
                    install_path,
                    ext,
                    url,
                } => Some(VersionOrUrl::Url(VerbatimParsedUrl {
                    parsed_url: ParsedUrl::Path(ParsedPathUrl {
                        url: url.to_url(),
                        install_path,
                        ext,
                    }),
                    verbatim: url,
                })),
                RequirementSource::Directory {
                    install_path,
                    editable,
                    r#virtual,
                    url,
                } => Some(VersionOrUrl::Url(VerbatimParsedUrl {
                    parsed_url: ParsedUrl::Directory(ParsedDirectoryUrl {
                        url: url.to_url(),
                        install_path,
                        editable,
                        r#virtual,
                    }),
                    verbatim: url,
                })),
            },
        }
    }
}

impl From<uv_pep508::Requirement<VerbatimParsedUrl>> for Requirement {
    /// Convert a [`uv_pep508::Requirement`] to a [`Requirement`].
    fn from(requirement: uv_pep508::Requirement<VerbatimParsedUrl>) -> Self {
        let source = match requirement.version_or_url {
            None => RequirementSource::Registry {
                specifier: VersionSpecifiers::empty(),
                index: None,
                conflict: None,
            },
            // The most popular case: just a name, a version range and maybe extras.
            Some(VersionOrUrl::VersionSpecifier(specifier)) => RequirementSource::Registry {
                specifier,
                index: None,
                conflict: None,
            },
            Some(VersionOrUrl::Url(url)) => {
                RequirementSource::from_parsed_url(url.parsed_url, url.verbatim)
            }
        };
        Self {
            name: requirement.name,
            groups: Box::new([]),
            extras: requirement.extras,
            marker: requirement.marker,
            source,
            scope: RequirementScope::Global,
            origin: requirement.origin,
            provenance: None,
        }
    }
}

impl Display for Requirement {
    /// Display the [`Requirement`], with the intention of being shown directly to a user, rather
    /// than for inclusion in a `requirements.txt` file.
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)?;
        if !self.extras.is_empty() {
            write!(
                f,
                "[{}]",
                self.extras
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            )?;
        }
        self.source.fmt_with_url_prefix(f, Some(" @ "))?;
        if let Some(marker) = self.marker.contents() {
            write!(f, " ; {marker}")?;
        }
        Ok(())
    }
}

impl CacheKey for Requirement {
    fn cache_key(&self, state: &mut CacheKeyHasher) {
        self.name.as_str().cache_key(state);

        self.groups.len().cache_key(state);
        for group in &self.groups {
            group.as_str().cache_key(state);
        }

        self.extras.len().cache_key(state);
        for extra in &self.extras {
            extra.as_str().cache_key(state);
        }

        if let Some(marker) = self.marker.contents() {
            1u8.cache_key(state);
            marker.to_string().cache_key(state);
        } else {
            0u8.cache_key(state);
        }

        match &self.source {
            RequirementSource::Registry {
                specifier,
                index,
                conflict: _,
            } => {
                0u8.cache_key(state);
                specifier.len().cache_key(state);
                for spec in specifier.iter() {
                    spec.operator().as_str().cache_key(state);
                    spec.version().cache_key(state);
                }
                if let Some(index) = index {
                    1u8.cache_key(state);
                    index.url.cache_key(state);
                } else {
                    0u8.cache_key(state);
                }
                // `conflict` is intentionally omitted
            }
            RequirementSource::Url {
                location,
                subdirectory,
                ext,
                url,
            } => {
                1u8.cache_key(state);
                location.cache_key(state);
                if let Some(subdirectory) = subdirectory {
                    1u8.cache_key(state);
                    subdirectory.display().to_string().cache_key(state);
                } else {
                    0u8.cache_key(state);
                }
                ext.name().cache_key(state);
                url.cache_key(state);
            }
            RequirementSource::GitDirectory {
                git,
                subdirectory,
                url,
            } => {
                2u8.cache_key(state);
                git.to_string().cache_key(state);
                if let Some(subdirectory) = subdirectory {
                    1u8.cache_key(state);
                    subdirectory.display().to_string().cache_key(state);
                } else {
                    0u8.cache_key(state);
                }
                if git.lfs().enabled() {
                    1u8.cache_key(state);
                }
                url.cache_key(state);
            }
            RequirementSource::GitPath {
                git,
                install_path,
                ext,
                url,
            } => {
                5u8.cache_key(state);
                git.to_string().cache_key(state);
                install_path.cache_key(state);
                ext.name().cache_key(state);
                if git.lfs().enabled() {
                    1u8.cache_key(state);
                }
                url.cache_key(state);
            }
            RequirementSource::Path {
                install_path,
                ext,
                url,
            } => {
                3u8.cache_key(state);
                install_path.cache_key(state);
                ext.name().cache_key(state);
                url.cache_key(state);
            }
            RequirementSource::Directory {
                install_path,
                editable,
                r#virtual,
                url,
            } => {
                4u8.cache_key(state);
                install_path.cache_key(state);
                editable.cache_key(state);
                r#virtual.cache_key(state);
                url.cache_key(state);
            }
        }

        // `origin` is intentionally omitted
    }
}

/// The different locations with can install a distribution from: Version specifier (from an index),
/// HTTP(S) URL, git repository, and path.
///
/// We store both the parsed fields (such as the plain url and the subdirectory) and the joined
/// PEP 508 style url (e.g. `file:///<path>#subdirectory=<subdirectory>`) since we need both in
/// different locations.
#[derive(Hash, Clone, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "StoredRequirementSource", into = "StoredRequirementSource")]
pub enum RequirementSource {
    /// The requirement has a version specifier, such as `foo >1,<2`.
    Registry {
        specifier: VersionSpecifiers,
        /// Choose a version from the index at the given URL.
        index: Option<IndexMetadata>,
        /// The conflict item associated with the source, if any.
        conflict: Option<ConflictItem>,
    },
    // TODO(konsti): Track and verify version specifier from `project.dependencies` matches the
    // version in remote location.
    /// A remote `http://` or `https://` URL, either a built distribution,
    /// e.g. `foo @ https://example.org/foo-1.0-py3-none-any.whl`, or a source distribution,
    /// e.g.`foo @ https://example.org/foo-1.0.zip`.
    Url {
        /// The remote location of the archive file, without subdirectory fragment.
        location: SafeUrl<Raw>,
        /// For source distributions, the path to the distribution if it is not in the archive
        /// root.
        subdirectory: Option<Box<Path>>,
        /// The file extension, e.g. `tar.gz`, `zip`, etc.
        ext: DistExtension,
        /// The PEP 508 style URL in the format
        /// `<scheme>://<domain>/<path>#subdirectory=<subdirectory>`.
        url: VerbatimUrl,
    },
    /// A remote Git source tree, over either HTTPS or SSH.
    GitDirectory {
        /// The repository URL and reference to the commit to use.
        git: GitUrl,
        /// The path to the source distribution if it is not in the repository root.
        subdirectory: Option<Box<Path>>,
        /// The PEP 508 style url in the format
        /// `git+<scheme>://<domain>/<path>@<rev>#subdirectory=<subdirectory>`.
        url: VerbatimUrl,
    },
    /// A remote Git archive, over either HTTPS or SSH.
    GitPath {
        /// The repository URL and reference to the commit to use.
        git: GitUrl,
        /// The path to the file in the repository.
        install_path: PathBuf,
        /// The file extension, e.g. `tar.gz`, `zip`, etc.
        ext: DistExtension,
        /// The PEP 508 style url in the format
        /// `git+<scheme>://<domain>/<path>@<rev>#subdirectory=<subdirectory>`.
        url: VerbatimUrl,
    },
    /// A local built or source distribution, either from a path or a `file://` URL. It can either
    /// be a binary distribution (a `.whl` file) or a source distribution archive (a `.zip` or
    /// `.tar.gz` file).
    Path {
        /// The absolute path to the distribution which we use for installing.
        install_path: Box<Path>,
        /// The file extension, e.g. `tar.gz`, `zip`, etc.
        ext: DistExtension,
        /// The PEP 508 style URL in the format
        /// `file:///<path>#subdirectory=<subdirectory>`.
        url: VerbatimUrl,
    },
    /// A local source tree (a directory with a pyproject.toml in, or a legacy
    /// source distribution with only a setup.py but non pyproject.toml in it).
    Directory {
        /// The absolute path to the distribution which we use for installing.
        install_path: Box<Path>,
        /// For a source tree (a directory), whether to install as an editable.
        editable: Option<bool>,
        /// For a source tree (a directory), whether the project should be built and installed.
        r#virtual: Option<bool>,
        /// The PEP 508 style URL in the format
        /// `file:///<path>#subdirectory=<subdirectory>`.
        url: VerbatimUrl,
    },
}

impl std::fmt::Debug for RequirementSource {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Registry {
                specifier,
                index,
                conflict,
            } => f
                .debug_struct("Registry")
                .field("specifier", specifier)
                .field("index", index)
                .field("conflict", conflict)
                .finish(),
            Self::Url {
                location,
                subdirectory,
                ext,
                url,
            } => f
                .debug_struct("Url")
                .field("location", location)
                .field("subdirectory", subdirectory)
                .field("ext", ext)
                .field("url", url)
                .finish(),
            Self::GitDirectory {
                git,
                subdirectory,
                url,
            } => f
                .debug_struct("GitDirectory")
                .field("git", git)
                .field("subdirectory", subdirectory)
                .field("url", url)
                .finish(),
            Self::GitPath {
                git,
                install_path,
                ext,
                url,
            } => f
                .debug_struct("GitPath")
                .field("git", git)
                .field("install_path", install_path)
                .field("ext", ext)
                .field("url", url)
                .finish(),
            Self::Path {
                install_path,
                ext,
                url,
            } => {
                let mut fields = f.debug_struct("Path");
                if url.redacted_path_url().is_none() {
                    fields.field("install_path", install_path);
                }
                fields.field("ext", ext).field("url", url).finish()
            }
            Self::Directory {
                install_path,
                editable,
                r#virtual,
                url,
            } => {
                let mut fields = f.debug_struct("Directory");
                if url.redacted_path_url().is_none() {
                    fields.field("install_path", install_path);
                }
                fields
                    .field("editable", editable)
                    .field("virtual", r#virtual)
                    .field("url", url)
                    .finish()
            }
        }
    }
}

impl RequirementSource {
    /// The protected location to store alongside a file or local Git requirement.
    pub fn file_url_reference(&self) -> Option<String> {
        match self {
            Self::Path { url, .. } | Self::Directory { url, .. } => url.file_url_reference(),
            Self::GitPath { url, .. } | Self::GitDirectory { url, .. } => {
                url.absolute_file_url_reference()
            }
            Self::Registry { .. } | Self::Url { .. } => None,
        }
    }

    /// Fill a missing display location on a requirement from an older lockfile.
    pub fn restore_file_url_reference(&mut self, reference: &str) {
        let (Self::Path { url, .. }
        | Self::Directory { url, .. }
        | Self::GitPath { url, .. }
        | Self::GitDirectory { url, .. }) = self
        else {
            return;
        };
        if url.file_url_reference().is_none() {
            *url = url
                .clone()
                .with_file_url_reference(Some(reference.to_owned()));
        }
    }

    /// Construct a [`RequirementSource`] for a URL source, given a URL parsed into components and
    /// the PEP 508 string (after the `@`) as [`VerbatimUrl`].
    pub(crate) fn from_parsed_url(parsed_url: ParsedUrl, url: VerbatimUrl) -> Self {
        match parsed_url {
            ParsedUrl::Path(local_file) => Self::Path {
                install_path: local_file.install_path.clone(),
                ext: local_file.ext,
                url,
            },
            ParsedUrl::Directory(directory) => Self::Directory {
                install_path: directory.install_path.clone(),
                editable: directory.editable,
                r#virtual: directory.r#virtual,
                url,
            },
            ParsedUrl::GitDirectory(git) => Self::GitDirectory {
                url,
                git: git.url,
                subdirectory: git.subdirectory,
            },
            ParsedUrl::GitPath(git) => Self::GitPath {
                url,
                git: git.url,
                install_path: git.install_path.clone(),
                ext: git.ext,
            },
            ParsedUrl::Archive(archive) => Self::Url {
                url,
                location: archive.url.with_policy(Raw),
                subdirectory: archive.subdirectory,
                ext: archive.ext,
            },
        }
    }

    /// Convert the source to a [`VerbatimParsedUrl`], if it's a URL source.
    pub fn to_verbatim_parsed_url(&self) -> Option<VerbatimParsedUrl> {
        match self {
            Self::Registry { .. } => None,
            Self::Url {
                location,
                subdirectory,
                ext,
                url,
            } => Some(VerbatimParsedUrl {
                parsed_url: ParsedUrl::Archive(ParsedArchiveUrl::from_source(
                    location.as_url().clone(),
                    subdirectory.clone(),
                    *ext,
                )),
                verbatim: url.clone(),
            }),
            Self::Path {
                install_path,
                ext,
                url,
            } => Some(VerbatimParsedUrl {
                parsed_url: ParsedUrl::Path(ParsedPathUrl::from_source(
                    install_path.clone(),
                    *ext,
                    url.to_url(),
                )),
                verbatim: url.clone(),
            }),
            Self::Directory {
                install_path,
                editable,
                r#virtual,
                url,
            } => Some(VerbatimParsedUrl {
                parsed_url: ParsedUrl::Directory(ParsedDirectoryUrl::from_source(
                    install_path.clone(),
                    *editable,
                    *r#virtual,
                    url.to_url(),
                )),
                verbatim: url.clone(),
            }),
            Self::GitDirectory {
                git,
                subdirectory,
                url,
            } => Some(VerbatimParsedUrl {
                parsed_url: ParsedUrl::GitDirectory(ParsedGitDirectoryUrl::from_source(
                    git.clone(),
                    subdirectory.clone(),
                )),
                verbatim: url.clone(),
            }),
            Self::GitPath {
                git,
                install_path,
                ext,
                url,
            } => Some(VerbatimParsedUrl {
                parsed_url: ParsedUrl::GitPath(ParsedGitPathUrl::from_source(
                    git.clone(),
                    install_path.clone(),
                    *ext,
                )),
                verbatim: url.clone(),
            }),
        }
    }

    /// Returns `true` if the source is empty.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Registry { specifier, .. } => specifier.is_empty(),
            Self::Url { .. }
            | Self::GitPath { .. }
            | Self::GitDirectory { .. }
            | Self::Path { .. }
            | Self::Directory { .. } => false,
        }
    }

    /// If the source is the registry, return the version specifiers
    pub fn version_specifiers(&self) -> Option<&VersionSpecifiers> {
        match self {
            Self::Registry { specifier, .. } => Some(specifier),
            Self::Url { .. }
            | Self::GitPath { .. }
            | Self::GitDirectory { .. }
            | Self::Path { .. }
            | Self::Directory { .. } => None,
        }
    }

    /// Convert the source to a [`RequirementSource`] relative to the given path.
    fn relative_to(self, path: &Path) -> Result<Self, io::Error> {
        match self {
            Self::Registry { .. }
            | Self::Url { .. }
            | Self::GitPath { .. }
            | Self::GitDirectory { .. } => Ok(self),
            Self::Path {
                install_path,
                ext,
                url,
            } => Ok(Self::Path {
                install_path: try_relative_to_if(&install_path, path, url.prefers_relative())?
                    .into_boxed_path(),
                ext,
                url,
            }),
            Self::Directory {
                install_path,
                editable,
                r#virtual,
                url,
                ..
            } => Ok(Self::Directory {
                install_path: try_relative_to_if(&install_path, path, url.prefers_relative())?
                    .into_boxed_path(),
                editable,
                r#virtual,
                url,
            }),
        }
    }

    /// Convert the source to a [`RequirementSource`] with an absolute path based on the given root.
    #[must_use]
    fn into_absolute(self, root: &Path) -> Self {
        match self {
            Self::Registry { .. }
            | Self::Url { .. }
            | Self::GitPath { .. }
            | Self::GitDirectory { .. } => self,
            Self::Path {
                install_path,
                ext,
                url,
            } => Self::Path {
                install_path: normalize_path(root.join(install_path))
                    .into_owned()
                    .into_boxed_path(),
                ext,
                url,
            },
            Self::Directory {
                install_path,
                editable,
                r#virtual,
                url,
                ..
            } => Self::Directory {
                install_path: normalize_path(root.join(install_path))
                    .into_owned()
                    .into_boxed_path(),
                editable,
                r#virtual,
                url,
            },
        }
    }
}

impl Display for RequirementSource {
    /// Display the [`RequirementSource`], with the intention of being shown directly to a user,
    /// rather than for inclusion in a `requirements.txt` file.
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        self.fmt_with_url_prefix(f, None)
    }
}

impl RequirementSource {
    fn fmt_with_url_prefix(&self, f: &mut Formatter<'_>, prefix: Option<&str>) -> std::fmt::Result {
        match self {
            Self::Registry {
                specifier, index, ..
            } => {
                write!(f, "{specifier}")?;
                if let Some(index) = index {
                    write!(f, " (index: {})", index.url)?;
                }
            }
            Self::Url { url, .. } => {
                write!(f, "{}{url}", prefix.unwrap_or(" "))?;
            }
            Self::GitDirectory {
                url,
                git,
                subdirectory,
            } => {
                let git = git.for_report(url.file_url_for_report());
                write!(f, "{}git+{}", prefix.unwrap_or(" "), git.url())?;
                if let Some(reference) = git.reference().as_url_rev() {
                    write!(f, "@{reference}")?;
                }
                if let Some(subdirectory) = subdirectory {
                    writeln!(f, "#subdirectory={}", subdirectory.display())?;
                }
                if git.lfs().enabled() {
                    writeln!(
                        f,
                        "{}lfs=true",
                        if subdirectory.is_some() { "&" } else { "#" }
                    )?;
                }
            }
            Self::GitPath {
                url,
                git,
                install_path,
                ext: _,
            } => {
                let git = git.for_report(url.file_url_for_report());
                write!(f, "{}git+{}", prefix.unwrap_or(" "), git.url())?;
                if let Some(reference) = git.reference().as_url_rev() {
                    write!(f, "@{reference}")?;
                }
                write!(f, "#path={}", install_path.display())?;
                if git.lfs().enabled() {
                    write!(f, "&lfs=true")?;
                }
                writeln!(f)?;
            }
            Self::Path { url, .. } | Self::Directory { url, .. } => {
                write!(f, "{}{url}", prefix.unwrap_or_default())?;
            }
        }
        Ok(())
    }
}

/// The diagnostic location is independent of the fields selecting the package source.
/// Deserialize it outside the untagged enum so invalid metadata fails the whole record.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRequirementSource {
    #[serde(flatten)]
    source: RequirementSourceWire,
    #[serde(rename = "file-url", skip_serializing_if = "Option::is_none")]
    file_url: Option<String>,
}

impl From<RequirementSource> for StoredRequirementSource {
    fn from(source: RequirementSource) -> Self {
        let file_url = source.file_url_reference();
        Self {
            source: source.into(),
            file_url,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum RequirementSourceWire {
    /// Ex) `source = { git = "<https://github.com/astral-test/uv-public-pypackage?rev=0.0.1#0dacfd662c64cb4ceb16e6cf65a157a8b715b979>" }`
    Git { git: String },
    /// Ex) `source = { url = "<https://example.org/foo-1.0.zip>" }`
    Direct {
        url: SafeUrl<Raw>,
        subdirectory: Option<PortablePathBuf>,
    },
    /// Ex) `source = { path = "/home/ferris/iniconfig-2.0.0-py3-none-any.whl" }`
    Path { path: PortablePathBuf },
    /// Ex) `source = { directory = "/home/ferris/iniconfig" }`
    Directory { directory: PortablePathBuf },
    /// Ex) `source = { editable = "/home/ferris/iniconfig" }`
    Editable { editable: PortablePathBuf },
    /// Ex) `source = { editable = "/home/ferris/iniconfig" }`
    Virtual { r#virtual: PortablePathBuf },
    /// Ex) `source = { specifier = "foo >1,<2" }`
    Registry {
        #[serde(skip_serializing_if = "VersionSpecifiers::is_empty", default)]
        specifier: VersionSpecifiers,
        index: Option<SafeUrl<Stripped>>,
        conflict: Option<ConflictItem>,
    },
}

impl From<RequirementSource> for RequirementSourceWire {
    fn from(value: RequirementSource) -> Self {
        match value {
            RequirementSource::Registry {
                specifier,
                index,
                conflict,
            } => {
                let index = index.map(|index| index.url.into_url());
                Self::Registry {
                    specifier,
                    index,
                    conflict,
                }
            }
            RequirementSource::Url {
                subdirectory,
                location,
                ext: _,
                url: _,
            } => Self::Direct {
                url: location,
                subdirectory: subdirectory.map(PortablePathBuf::from),
            },
            RequirementSource::GitDirectory {
                git,
                subdirectory,
                url: _,
            } => {
                let mut url = git.url().clone();

                // Remove the credentials.
                url.remove_credentials();

                // Clear out any existing state.
                url.set_fragment(None);
                url.set_query(None);

                // Put the subdirectory in the query.
                if let Some(subdirectory) = subdirectory
                    .as_deref()
                    .map(PortablePath::from)
                    .as_ref()
                    .map(PortablePath::to_string)
                {
                    url.query_pairs_mut()
                        .append_pair("subdirectory", &subdirectory);
                }

                // Persist lfs=true in the distribution metadata only when explicitly enabled.
                if git.lfs().enabled() {
                    url.query_pairs_mut().append_pair("lfs", "true");
                }

                // Put the requested reference in the query.
                match git.reference() {
                    GitReference::Commit(commit) => {
                        url.query_pairs_mut().append_pair("rev", commit.as_str());
                    }
                    GitReference::Branch(branch) => {
                        url.query_pairs_mut().append_pair("branch", branch.as_str());
                    }
                    GitReference::Tag(tag) => {
                        url.query_pairs_mut().append_pair("tag", tag.as_str());
                    }
                    GitReference::BranchOrTag(rev)
                    | GitReference::BranchOrTagOrCommit(rev)
                    | GitReference::NamedRef(rev) => {
                        url.query_pairs_mut().append_pair("rev", rev.as_str());
                    }
                    GitReference::DefaultBranch => {}
                }

                // Put the resolved commit in the fragment.
                if let Some(commit) = git.resolved_commit() {
                    url.set_fragment(Some(commit.as_str()));
                }

                Self::Git {
                    git: url.to_string(),
                }
            }
            RequirementSource::GitPath {
                git,
                install_path,
                ext: _,
                url: _,
            } => {
                let mut url = git.url().clone();

                // Remove the credentials.
                url.remove_credentials();

                // Clear out any existing state.
                url.set_fragment(None);
                url.set_query(None);

                // Put the path in the query.
                if let Some(install_path) = install_path.to_str() {
                    url.query_pairs_mut().append_pair("path", install_path);
                }

                // Put the requested reference in the query.
                match git.reference() {
                    GitReference::Commit(commit) => {
                        url.query_pairs_mut().append_pair("rev", commit.as_str());
                    }
                    GitReference::Branch(branch) => {
                        url.query_pairs_mut().append_pair("branch", branch.as_str());
                    }
                    GitReference::Tag(tag) => {
                        url.query_pairs_mut().append_pair("tag", tag.as_str());
                    }
                    GitReference::BranchOrTag(rev)
                    | GitReference::BranchOrTagOrCommit(rev)
                    | GitReference::NamedRef(rev) => {
                        url.query_pairs_mut().append_pair("rev", rev.as_str());
                    }
                    GitReference::DefaultBranch => {}
                }

                // Persist lfs=true in the distribution metadata only when explicitly enabled.
                if git.lfs().enabled() {
                    url.query_pairs_mut().append_pair("lfs", "true");
                }

                // Put the resolved commit in the fragment.
                if let Some(commit) = git.resolved_commit() {
                    url.set_fragment(Some(commit.as_str()));
                }

                Self::Git {
                    git: url.to_string(),
                }
            }
            RequirementSource::Path {
                install_path,
                ext: _,
                url: _,
            } => Self::Path {
                path: PortablePathBuf::from(install_path),
            },
            RequirementSource::Directory {
                install_path,
                editable,
                r#virtual,
                url: _,
            } => {
                if editable.unwrap_or(false) {
                    Self::Editable {
                        editable: PortablePathBuf::from(install_path),
                    }
                } else if r#virtual.unwrap_or(false) {
                    Self::Virtual {
                        r#virtual: PortablePathBuf::from(install_path),
                    }
                } else {
                    Self::Directory {
                        directory: PortablePathBuf::from(install_path),
                    }
                }
            }
        }
    }
}

impl TryFrom<StoredRequirementSource> for RequirementSource {
    type Error = RequirementError;

    fn try_from(wire: StoredRequirementSource) -> Result<Self, RequirementError> {
        let path_url = |path: &Path, file_url| -> Result<_, RequirementError> {
            let path = uv_fs::absolute_path(path)?;
            Ok(VerbatimUrl::from_normalized_path(normalize_path(path))?
                .with_file_url_reference(file_url))
        };
        match wire.source {
            RequirementSourceWire::Registry {
                specifier,
                index,
                conflict,
            } => Ok(Self::Registry {
                specifier,
                index: index
                    .map(|index| IndexMetadata::from(IndexUrl::from(VerbatimUrl::from_url(index)))),
                conflict,
            }),
            RequirementSourceWire::Git { git } => {
                let mut repository = SafeUrl::parse(&git)?;

                let mut reference = GitReference::DefaultBranch;
                let mut subdirectory: Option<PortablePathBuf> = None;
                let mut lfs = GitLfs::Disabled;
                let mut path: Option<PortablePathBuf> = None;
                for (key, val) in repository.query_pairs() {
                    match &*key {
                        "tag" => reference = GitReference::Tag(val.into_owned()),
                        "branch" => reference = GitReference::Branch(val.into_owned()),
                        "rev" => reference = GitReference::from_rev(val.into_owned()),
                        "subdirectory" => {
                            subdirectory = Some(PortablePathBuf::from(val.as_ref()));
                        }
                        "lfs" => lfs = GitLfs::from(val.eq_ignore_ascii_case("true")),
                        "path" => {
                            path = Some(PortablePathBuf::from(val.as_ref()));
                        }
                        _ => {}
                    }
                }

                let precise = repository.fragment().map(GitOid::from_str).transpose()?;

                // Clear out any existing state.
                repository.set_fragment(None);
                repository.set_query(None);

                // Remove the credentials.
                repository.remove_credentials();

                // Create a PEP 508-compatible URL.
                let mut url = SafeUrl::parse(&format!("git+{repository}"))?;
                if let Some(rev) = reference.as_url_rev() {
                    let path = format!("{}@{}", url.path(), rev);
                    url.set_path(&path);
                }
                let mut frags: Vec<String> = Vec::new();
                if let Some(subdirectory) = subdirectory.as_ref() {
                    frags.push(format!("subdirectory={subdirectory}"));
                }
                // Preserve that we're using Git LFS in the Verbatim Url representations
                if lfs.enabled() {
                    frags.push("lfs=true".to_string());
                }
                if let Some(path) = path.as_ref() {
                    frags.push(format!("path={path}"));
                }
                if !frags.is_empty() {
                    url.set_fragment(Some(&frags.join("&")));
                }
                let url = VerbatimUrl::from_url(url).with_file_url_reference(wire.file_url);
                let git = GitUrl::from_fields(repository, reference, precise, lfs)?;

                if let Some(install_path) = path.map(Box::<Path>::from).map(PathBuf::from) {
                    Ok(Self::GitPath {
                        git,
                        ext: DistExtension::from_path(install_path.as_path()).map_err(|err| {
                            ParsedUrlError::MissingExtensionPath(install_path.as_path().into(), err)
                        })?,
                        install_path,
                        url,
                    })
                } else {
                    Ok(Self::GitDirectory {
                        git,
                        subdirectory: subdirectory.map(Box::<Path>::from),
                        url,
                    })
                }
            }
            RequirementSourceWire::Direct { url, subdirectory } => {
                let location = url.clone();

                // Create a PEP 508-compatible URL.
                let mut url = url.into_url();
                if let Some(subdirectory) = &subdirectory {
                    url.set_fragment(Some(&format!("subdirectory={subdirectory}")));
                }

                Ok(Self::Url {
                    location,
                    subdirectory: subdirectory.map(Box::<Path>::from),
                    ext: DistExtension::from_path(url.path())
                        .map_err(|err| ParsedUrlError::MissingExtensionUrl(url.to_string(), err))?,
                    url: VerbatimUrl::from_url(url),
                })
            }
            // TODO(charlie): The use of `CWD` here is incorrect. These should be resolved relative
            // to the workspace root, but we don't have access to it here. When comparing these
            // sources in the lockfile, we replace the URL anyway. Ideally, we'd either remove the
            // URL field or make it optional.
            RequirementSourceWire::Path { path } => {
                let path = Box::<Path>::from(path);
                let url = path_url(&path, wire.file_url)?;
                Ok(Self::Path {
                    ext: DistExtension::from_path(&path).map_err(|err| {
                        ParsedUrlError::MissingExtensionPath(path.as_ref().into(), err)
                    })?,
                    install_path: path,
                    url,
                })
            }
            RequirementSourceWire::Directory { directory } => {
                let directory = Box::<Path>::from(directory);
                let url = path_url(&directory, wire.file_url)?;
                Ok(Self::Directory {
                    install_path: directory,
                    editable: Some(false),
                    r#virtual: Some(false),
                    url,
                })
            }
            RequirementSourceWire::Editable { editable } => {
                let editable = Box::<Path>::from(editable);
                let url = path_url(&editable, wire.file_url)?;
                Ok(Self::Directory {
                    install_path: editable,
                    editable: Some(true),
                    r#virtual: Some(false),
                    url,
                })
            }
            RequirementSourceWire::Virtual { r#virtual } => {
                let r#virtual = Box::<Path>::from(r#virtual);
                let url = path_url(&r#virtual, wire.file_url)?;
                Ok(Self::Directory {
                    install_path: r#virtual,
                    editable: Some(false),
                    r#virtual: Some(true),
                    url,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::error::Error;
    use std::path::PathBuf;

    use uv_cache_key::{cache_digest, hash_digest};
    use uv_errors::SourceFile;
    use uv_pep508::{MarkerTree, VerbatimUrl};
    use uv_pypi_types::VerbatimParsedUrl;

    use crate::{Requirement, RequirementProvenance, RequirementScope, RequirementSource};

    #[test]
    fn provenance_is_not_requirement_identity() -> Result<(), Box<dyn std::error::Error>> {
        let plain = Requirement::from(
            "pypyp==1,>=1.2".parse::<uv_pep508::Requirement<VerbatimParsedUrl>>()?,
        );
        let scoped = Requirement {
            scope: RequirementScope::Group {
                package: "project".parse()?,
                group: "test".parse()?,
            },
            ..plain.clone()
        };
        assert_ne!(plain, scoped);
        assert_ne!(plain.cmp(&scoped), Ordering::Equal);
        assert_ne!(hash_digest(&plain), hash_digest(&scoped));
        for plain in [plain, scoped] {
            let first = Requirement {
                provenance: Some(
                    RequirementProvenance::new(
                        SourceFile::new("first.in", "pypyp==1,>=1.2\n"),
                        0..14,
                    )
                    .with_source_text(),
                ),
                ..plain.clone()
            };
            let second = Requirement {
                provenance: Some(RequirementProvenance::new(
                    SourceFile::new("second.in", "# another occurrence\npypyp==1,>=1.2\n"),
                    21..35,
                )),
                ..plain.clone()
            };

            assert_eq!(first, plain);
            assert_eq!(first, second);
            assert_eq!(first.cmp(&second), Ordering::Equal);
            assert_eq!(hash_digest(&first), hash_digest(&plain));
            assert_eq!(hash_digest(&first), hash_digest(&second));
            assert_eq!(cache_digest(&first), cache_digest(&plain));
            assert_eq!(cache_digest(&first), cache_digest(&second));

            let encoded = toml::Value::try_from(&first)?;
            assert_eq!(encoded, toml::Value::try_from(&plain)?);
            assert_eq!(encoded, toml::Value::try_from(&second)?);
            let decoded: Requirement = encoded.try_into()?;
            assert_eq!(
                decoded,
                Requirement {
                    scope: RequirementScope::Global,
                    ..plain.clone()
                }
            );
            assert!(decoded.provenance.is_none());
        }
        Ok(())
    }

    #[test]
    fn provenance_requires_an_unambiguous_occurrence() {
        let text = "pypyp==1,>=1.2\npypyp==1,>=1.2\n";
        let first = RequirementProvenance::new(SourceFile::new("requirements.in", text), 0..14);
        let visible = first.clone().with_source_text();
        let reparsed = RequirementProvenance::new(SourceFile::new("requirements.in", text), 0..14);
        let second = RequirementProvenance::new(SourceFile::new("requirements.in", text), 15..29);
        let changed = RequirementProvenance::new(
            SourceFile::new("requirements.in", "pypyp==2,>=2.2\n"),
            0..14,
        );

        assert!(
            visible
                .unambiguous_with(&visible.clone())
                .is_some_and(|merged| merged.show_source)
        );
        assert!(
            visible
                .unambiguous_with(&first)
                .is_some_and(|merged| !merged.show_source)
        );
        assert!(first.unambiguous_with(&reparsed).is_none());
        assert!(first.unambiguous_with(&second).is_none());
        assert!(first.unambiguous_with(&changed).is_none());
    }

    #[test]
    fn roundtrip() {
        let requirement = Requirement {
            name: "foo".parse().unwrap(),
            extras: Box::new([]),
            groups: Box::new([]),
            marker: MarkerTree::TRUE,
            source: RequirementSource::Registry {
                specifier: ">1,<2".parse().unwrap(),
                index: None,
                conflict: None,
            },
            scope: RequirementScope::Global,
            origin: None,
            provenance: None,
        };

        let raw = toml::to_string(&requirement).unwrap();
        let deserialized: Requirement = toml::from_str(&raw).unwrap();
        assert_eq!(requirement, deserialized);

        let path = if cfg!(windows) {
            "C:\\home\\ferris\\foo"
        } else {
            "/home/ferris/foo"
        };
        let requirement = Requirement {
            name: "foo".parse().unwrap(),
            extras: Box::new([]),
            groups: Box::new([]),
            marker: MarkerTree::TRUE,
            source: RequirementSource::Directory {
                install_path: PathBuf::from(path).into_boxed_path(),
                editable: Some(false),
                r#virtual: Some(false),
                url: VerbatimUrl::from_absolute_path(path).unwrap(),
            },
            scope: RequirementScope::Global,
            origin: None,
            provenance: None,
        };

        let raw = toml::to_string(&requirement).unwrap();
        let deserialized: Requirement = toml::from_str(&raw).unwrap();
        assert_eq!(requirement, deserialized);
    }

    #[test]
    fn reject_invalid_file_url() {
        let raw = "name = 'demo'\npath = 'demo-1.0-py3-none-any.whl'\nfile-url = false";
        let error = toml::from_str::<Requirement>(raw).unwrap_err();
        assert_eq!(
            error.message(),
            "invalid type: boolean `false`, expected a string"
        );
    }

    #[test]
    fn roundtrip_git_commit() -> Result<(), Box<dyn Error>> {
        let raw = "git = \"https://example.com/repository?rev=0dacfd662c64cb4ceb16e6cf65a157a8b715b979\"\n";
        let source: RequirementSource = toml::from_str(raw)?;
        assert_eq!(toml::to_string(&source)?, raw);

        // A redundant precise fragment denotes the same requirement as the full commit revision.
        let resolved: RequirementSource = toml::from_str(
            "git = \"https://example.com/repository?rev=0dacfd662c64cb4ceb16e6cf65a157a8b715b979#0dacfd662c64cb4ceb16e6cf65a157a8b715b979\"",
        )?;
        assert_eq!(source, resolved);

        Ok(())
    }

    #[test]
    fn display_git_path_lfs() {
        let source: RequirementSource = toml::from_str(
            r#"git = "https://github.com/astral-sh/archive-in-git-test?lfs=true&path=archives%2Finiconfig-2.0.0-py3-none-any.whl""#,
        )
        .unwrap();

        assert_eq!(
            source.to_string(),
            " git+https://github.com/astral-sh/archive-in-git-test#path=archives/iniconfig-2.0.0-py3-none-any.whl&lfs=true\n"
        );

        let requirement = Requirement {
            name: "iniconfig".parse().unwrap(),
            extras: Box::new([]),
            groups: Box::new([]),
            marker: MarkerTree::TRUE,
            source,
            scope: RequirementScope::Global,
            origin: None,
            provenance: None,
        };
        assert_eq!(
            requirement.to_string(),
            "iniconfig @ git+https://github.com/astral-sh/archive-in-git-test#path=archives/iniconfig-2.0.0-py3-none-any.whl&lfs=true\n"
        );
    }
}
