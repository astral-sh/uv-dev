use std::borrow::Cow;
use std::str::FromStr;
use std::sync::Arc;

use astral_ini::Options;
use futures::{TryStreamExt, stream::FuturesOrdered};
use tracing::debug;
use url::Host;

use uv_distribution::{DistributionDatabase, Reporter};
use uv_distribution_filename::{DistExtension, SourceDistFilename, WheelFilename};
use uv_distribution_types::{
    BuildableSource, DirectSourceUrl, DirectorySourceUrl, GitDirectorySourceUrl, GitPathSourceUrl,
    Identifier, PathSourceUrl, RemoteSource, Requirement, SourceUrl, UnresolvedRequirement,
    UnresolvedRequirementSpecification, wheel_filename_from_path,
};
use uv_fs::Simplified;
use uv_normalize::PackageName;
use uv_pep508::{UnnamedRequirement, VersionOrUrl};
use uv_pypi_types::{Metadata10, ParsedUrl, PyProjectToml, VerbatimParsedUrl};
use uv_resolver::{InMemoryIndex, MetadataResponse};
use uv_types::{BuildContext, HashStrategy};

use crate::Error;

/// Like [`RequirementsSpecification`](crate::RequirementsSpecification), but with concrete names
/// for all requirements.
pub struct NamedRequirementsResolver<'a, Context: BuildContext> {
    /// Whether to check hashes for distributions.
    hasher: &'a HashStrategy,
    /// The in-memory index for resolving dependencies.
    index: &'a InMemoryIndex,
    /// The database for fetching and building distributions.
    database: DistributionDatabase<'a, Context>,
}

impl<'a, Context: BuildContext> NamedRequirementsResolver<'a, Context> {
    /// Instantiate a new [`NamedRequirementsResolver`].
    pub fn new(
        hasher: &'a HashStrategy,
        index: &'a InMemoryIndex,
        database: DistributionDatabase<'a, Context>,
    ) -> Self {
        Self {
            hasher,
            index,
            database,
        }
    }

    /// Set the [`Reporter`] to use for this resolver.
    #[must_use]
    pub fn with_reporter(self, reporter: Arc<dyn Reporter>) -> Self {
        Self {
            database: self.database.with_reporter(reporter),
            ..self
        }
    }

    /// Resolve any unnamed requirements in the specification.
    pub async fn resolve(
        self,
        requirements: impl Iterator<Item = UnnamedRequirement<VerbatimParsedUrl>>,
    ) -> Result<Vec<Requirement>, Error> {
        let Self {
            hasher,
            index,
            database,
        } = self;
        requirements
            .map(async |requirement| {
                let name = Self::infer_name(&requirement.url, hasher, index, &database).await?;
                Ok(Requirement::from(uv_pep508::Requirement {
                    name,
                    extras: requirement.extras,
                    version_or_url: Some(VersionOrUrl::Url(requirement.url)),
                    marker: requirement.marker,
                    origin: requirement.origin,
                }))
            })
            .collect::<FuturesOrdered<_>>()
            .try_collect()
            .await
    }

    /// Infer the package name for a given "unnamed" requirement.
    async fn infer_name(
        url: &VerbatimParsedUrl,
        hasher: &HashStrategy,
        index: &InMemoryIndex,
        database: &DistributionDatabase<'a, Context>,
    ) -> Result<PackageName, Error> {
        let source = match &url.parsed_url {
            // If the path points to a directory, attempt to read the name from static metadata.
            ParsedUrl::Directory(parsed_directory_url) => {
                let path = url
                    .verbatim
                    .display_path(&parsed_directory_url.install_path);
                // Attempt to read a `PKG-INFO` from the directory.
                if let Some(metadata) =
                    fs_err::read(parsed_directory_url.install_path.join("PKG-INFO"))
                        .ok()
                        .and_then(|contents| Metadata10::parse_pkg_info(&contents).ok())
                {
                    debug!(
                        "Found `PKG-INFO` metadata for `{path}` ({name})",
                        name = metadata.name
                    );
                    return Ok(metadata.name);
                }

                // Attempt to read a `pyproject.toml` file.
                let project_path = parsed_directory_url.install_path.join("pyproject.toml");
                if let Some(pyproject) =
                    fs_err::read_to_string(&project_path)
                        .ok()
                        .and_then(|contents| {
                            PyProjectToml::from_local_toml(
                                &contents,
                                project_path.user_display(),
                                url.verbatim.redacted_source_url().as_deref(),
                            )
                            .ok()
                        })
                {
                    // Read PEP 621 metadata from the `pyproject.toml`.
                    if let Some(project) = pyproject.project {
                        debug!(
                            "Found PEP 621 metadata for `{path}` in `pyproject.toml` ({name})",
                            name = project.name
                        );
                        return Ok(project.name);
                    }

                    // Read Poetry-specific metadata from the `pyproject.toml`.
                    if let Some(tool) = pyproject.tool
                        && let Some(poetry) = tool.poetry
                        && let Some(name) = poetry.name
                    {
                        debug!(
                            "Found Poetry metadata for `{path}` in `pyproject.toml` ({name})",
                            name = name
                        );
                        return Ok(name);
                    }
                }

                // Attempt to read a `setup.cfg` from the directory.
                if let Ok(contents) =
                    fs_err::read_to_string(parsed_directory_url.install_path.join("setup.cfg"))
                    && let Ok(setup_cfg) = Options::default().case_sensitive(true).parse(&contents)
                    && let Some(name) = setup_cfg.get("metadata", "name")
                    && let Ok(name) = PackageName::from_str(name)
                {
                    debug!(
                        "Found setuptools metadata for `{path}` in `setup.cfg` ({name})",
                        name = name
                    );
                    return Ok(name);
                }

                SourceUrl::Directory(DirectorySourceUrl {
                    url: &url.verbatim,
                    install_path: &parsed_directory_url.install_path,
                    editable: parsed_directory_url.editable,
                })
            }
            ParsedUrl::Path(parsed_path_url) => {
                let ext = match parsed_path_url.ext {
                    DistExtension::Source(ext) => ext,
                    DistExtension::Wheel => {
                        return Ok(wheel_filename_from_path(
                            &parsed_path_url.install_path,
                            &url.verbatim,
                        )?
                        .name);
                    }
                };
                SourceUrl::Path(PathSourceUrl {
                    url: &url.verbatim,
                    path: Cow::Borrowed(&parsed_path_url.install_path),
                    ext,
                })
            }
            ParsedUrl::Archive(parsed_archive_url) => {
                let ext = match parsed_archive_url.ext {
                    DistExtension::Source(ext) => ext,
                    DistExtension::Wheel => {
                        return Ok(WheelFilename::from_str(&url.verbatim.filename()?)?.name);
                    }
                };
                SourceUrl::Direct(DirectSourceUrl {
                    url: &url.verbatim,
                    subdirectory: parsed_archive_url.subdirectory.as_deref(),
                    ext,
                })
            }
            ParsedUrl::GitDirectory(parsed_git_url) => {
                SourceUrl::GitDirectory(GitDirectorySourceUrl {
                    url: &url.verbatim,
                    git: &parsed_git_url.url,
                    subdirectory: parsed_git_url.subdirectory.as_deref(),
                })
            }
            ParsedUrl::GitPath(parsed_git_url) => {
                let ext = match parsed_git_url.ext {
                    DistExtension::Source(ext) => ext,
                    DistExtension::Wheel => {
                        return Ok(wheel_filename_from_path(
                            &parsed_git_url.install_path,
                            &url.verbatim,
                        )?
                        .name);
                    }
                };
                SourceUrl::GitPath(GitPathSourceUrl {
                    url: &url.verbatim,
                    git: &parsed_git_url.url,
                    path: Cow::Borrowed(&parsed_git_url.install_path),
                    ext,
                })
            }
        };

        // For a direct source archive, the URL's filename may identify the package
        // (for example, `anyio-4.3.0.tar.gz`). A repository or directory can have an
        // arbitrary name, so obtain its package name from metadata.
        if matches!(&source, SourceUrl::Direct(_) | SourceUrl::Path(_))
            && let Some(filename) =
                url.verbatim.filename().ok().and_then(|filename| {
                    SourceDistFilename::parsed_normalized_filename(&filename).ok()
                })
        {
            // But ignore GitHub archives, like:
            //   https://github.com/python/mypy/archive/refs/heads/release-1.11.zip
            //
            // These have auto-generated filenames that will almost never match the package name.
            if url.verbatim.host() == Some(Host::Domain("github.com"))
                && url
                    .verbatim
                    .path_segments()
                    .is_some_and(|mut path_segments| {
                        path_segments.any(|segment| segment == "archive")
                    })
            {
                debug!(
                    "Rejecting inferred name from GitHub archive: {}",
                    url.verbatim
                );
            } else {
                return Ok(filename.name);
            }
        }

        // Fetch the metadata for the distribution.
        let id = source.distribution_id();
        if let Some(archive) = index
            .distributions()
            .get(&id)
            .as_deref()
            .and_then(|response| {
                if let MetadataResponse::Found(archive) = response {
                    Some(archive)
                } else {
                    None
                }
            })
        {
            // If the metadata is already in the index, return it.
            return Ok(archive.metadata.name.clone());
        }

        // Run the PEP 517 build process to extract metadata from the source distribution.
        let hashes = hasher.metadata_policy_for_url(source.url());
        let source = BuildableSource::Url(source);
        let archive = database
            .build_wheel_metadata(&source, hashes)
            .await
            .map_err(Box::new)?;

        let name = archive.metadata.name.clone();

        // Insert the metadata into the index.
        index
            .distributions()
            .done(id, Arc::new(MetadataResponse::Found(archive)));

        Ok(name)
    }
}

/// Partition input requirements into those with known names and those needing name resolution.
pub fn partition_requirements(
    requirements: Vec<UnresolvedRequirementSpecification>,
) -> (Vec<Requirement>, Vec<UnnamedRequirement<VerbatimParsedUrl>>) {
    let mut named = Vec::new();
    let mut unnamed = Vec::new();
    for spec in requirements {
        match spec.requirement {
            UnresolvedRequirement::Named(req) => named.push(req),
            UnresolvedRequirement::Unnamed(req) => unnamed.push(req),
        }
    }
    (named, unnamed)
}
