use std::borrow::Cow;
use std::fmt::Debug;
use std::path::Path;

use same_file::is_same_file;
use tracing::{debug, trace};

use uv_cache_info::{CacheInfo, CacheSource};
use uv_cache_key::{CanonicalUrl, GitUpstreamUrl};
use uv_distribution_filename::ExpandedTags;
use uv_distribution_types::{
    BuildInfo, BuildVariables, ConfigSettings, ExtraBuildRequirement, ExtraBuildRequires,
    ExtraBuildVariables, InstalledDirectUrlDist, InstalledDist, InstalledDistKind,
    PackageConfigSettings, RequirementSource,
};
use uv_git_types::GitLfs;
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_platform_tags::{AbiTag, IncompatibleTag, TagCompatibility, Tags};
use uv_pypi_types::{DirectUrl, VcsInfo, VcsKind};

use crate::InstallationStrategy;

/// Expected build settings when deciding whether to reuse an installed distribution.
#[derive(Debug, Clone, Copy)]
pub struct BuildSettings<'a> {
    pub config_settings: &'a ConfigSettings,
    pub config_settings_package: &'a PackageConfigSettings,
    pub extra_build_requires: &'a ExtraBuildRequires,
    pub extra_build_variables: &'a ExtraBuildVariables,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum SourceComparison {
    /// Identify an installed source using the origin recorded in `direct_url.json`.
    Origin,
    /// Determine whether a distribution can be reused for an installation.
    Reuse(InstallationStrategy),
}

#[derive(Debug, Copy, Clone)]
pub(crate) enum RequirementSatisfaction {
    Mismatch,
    Satisfied,
    OutOfDate,
    CacheInvalid,
}

/// Compare explicit source roots in the form used when reading a lockfile. A portable
/// path serializes the empty path as `.`, then deserializes `.` as an empty path.
fn locked_subdirectory(path: &Path) -> &Path {
    if path == Path::new(".") {
        Path::new("")
    } else {
        path
    }
}

/// Paths derived from a declaration may contain credentials as literal filenames.
/// Use the protected declaration when logging a comparison of these sources.
fn debug_location(value: &impl Debug, label: Option<String>) -> impl Debug + '_ {
    std::fmt::from_fn(move |f| match &label {
        Some(label) => Debug::fmt(label, f),
        None => Debug::fmt(value, f),
    })
}

impl RequirementSatisfaction {
    /// Returns true if a requirement is satisfied by an installed distribution.
    ///
    /// Returns an error if IO fails during a freshness check for a local path.
    pub(crate) fn check(
        name: &PackageName,
        distribution: &InstalledDist,
        source: &RequirementSource,
        version: Option<&Version>,
        installation: InstallationStrategy,
        tags: &Tags,
        build_settings: Option<BuildSettings<'_>>,
    ) -> Self {
        trace!(
            "Comparing installed with source: {:?} {:?}",
            distribution, source
        );

        // If the distribution was built with other settings, it is out of date.
        if let Some(build_settings) = build_settings
            && distribution.build_info().is_some_and(|dist_build_info| {
                let config_settings = config_settings_for(
                    name,
                    build_settings.config_settings,
                    build_settings.config_settings_package,
                );
                let extra_build_requires =
                    extra_build_requires_for(name, build_settings.extra_build_requires);
                let extra_build_variables =
                    extra_build_variables_for(name, build_settings.extra_build_variables);
                let build_info = BuildInfo::from_settings(
                    config_settings.into_owned(),
                    extra_build_requires.to_vec(),
                    extra_build_variables.cloned(),
                );
                dist_build_info != &build_info
            })
        {
            debug!("Build info mismatch for {name}: {distribution}");
            return Self::OutOfDate;
        }

        // Filter out already-installed packages.
        match Self::check_source(
            name,
            distribution,
            source,
            SourceComparison::Reuse(installation),
        ) {
            Self::Satisfied => {}
            other => return other,
        }

        // If the distribution isn't compatible with the current platform, it is a mismatch.
        if let Ok(Some(wheel_tags)) = distribution.read_tags() {
            if !wheel_tags.is_compatible(tags) {
                if let Some(hint) = generate_dist_compatibility_hint(wheel_tags, tags) {
                    debug!("Platform tags mismatch for `{distribution}`: {hint}");
                } else {
                    debug!("Platform tags mismatch for `{distribution}`");
                }
                return Self::Mismatch;
            }
        }

        // TODO(konsti): Check the installed wheel's variant against the current system properties.
        // Those can change even when the wheel and its platform tags stay the same.

        // If a resolved version is provided, check that it matches the installed version.
        // This is needed for sources that don't include explicit version specifiers (e.g.,
        // directory dependencies with dynamic versioning), where the resolver may have determined
        // a new version should be installed.
        if let Some(version) = version {
            if distribution.version() != version {
                debug!(
                    "Installed version does not match resolved version for {name}: {} vs. {}",
                    distribution.version(),
                    version
                );
                return Self::OutOfDate;
            }
        }

        // Otherwise, assume the requirement is up-to-date.
        Self::Satisfied
    }

    /// Compare the recorded source with a requirement for inspection or installation.
    pub(crate) fn check_source(
        name: &PackageName,
        distribution: &InstalledDist,
        source: &RequirementSource,
        comparison: SourceComparison,
    ) -> Self {
        match source {
            // If the requirement comes from a registry, check by name.
            RequirementSource::Registry { specifier, .. } => {
                // If the installed distribution is _not_ from a registry, reject it if and only if
                // we're in a stateless install.
                //
                // For example: the `uv pip` CLI is stateful, in that it "respects"
                // already-installed packages in the virtual environment. So if you run `uv pip
                // install ./path/to/idna`, and then `uv pip install anyio` (which depends on
                // `idna`), we'll "accept" the already-installed `idna` even though it is implicitly
                // being "required" as a registry package.
                //
                // The `uv sync` CLI is stateless, in that all requirements must be defined
                // declaratively ahead-of-time. So if you `uv sync` to install `./path/to/idna` and
                // later `uv sync` to install `anyio`, we'll know (during that second sync) if the
                // already-installed `idna` should come from the registry or not.
                if matches!(
                    comparison,
                    SourceComparison::Origin
                        | SourceComparison::Reuse(InstallationStrategy::Strict)
                ) {
                    if !matches!(distribution.kind, InstalledDistKind::Registry { .. }) {
                        debug!("Distribution type mismatch for {name}: {distribution:?}");
                        return Self::Mismatch;
                    }
                }

                if !specifier.contains(distribution.version()) {
                    return Self::Mismatch;
                }
            }
            RequirementSource::Url {
                // We use the location since `direct_url.json` also stores this URL, e.g.
                // `pip install git+https://github.com/tqdm/tqdm@cc372d09dcd5a5eabdc6ed4cf365bdb0be004d44#subdirectory=.`
                // records `"url": "https://github.com/tqdm/tqdm"` in `direct_url.json`.
                location: requested_url,
                subdirectory: requested_subdirectory,
                ext: _,
                url: _,
            } => {
                let InstalledDistKind::Url(InstalledDirectUrlDist {
                    origin,
                    editable,
                    cache_info,
                    ..
                }) = &distribution.kind
                else {
                    return Self::Mismatch;
                };
                let DirectUrl::ArchiveUrl {
                    url: installed_url,
                    archive_info: _,
                    subdirectory: installed_subdirectory,
                } = &origin.metadata
                else {
                    return Self::Mismatch;
                };

                if *editable {
                    return Self::Mismatch;
                }

                if requested_subdirectory.as_deref().map(locked_subdirectory)
                    != installed_subdirectory.as_deref().map(locked_subdirectory)
                {
                    return Self::Mismatch;
                }

                let mut installed = installed_url.as_url().clone();
                let mut requested = requested_url.as_url().clone();
                if matches!(comparison, SourceComparison::Origin) {
                    // A legacy direct_url.json can retain a hash fragment after a lockfile
                    // update. Archive origin is the location and the subdirectory checked above.
                    installed.set_fragment(None);
                    requested.set_fragment(None);
                }
                if CanonicalUrl::new(installed) != CanonicalUrl::new(requested) {
                    return Self::Mismatch;
                }

                // If the requirement came from a local path, check freshness.
                if matches!(comparison, SourceComparison::Reuse(_))
                    && requested_url.scheme() == "file"
                {
                    if let Ok(archive) = requested_url.to_file_path() {
                        let Some(cache_info) = cache_info.as_ref() else {
                            return Self::OutOfDate;
                        };
                        match CacheInfo::from_path(&archive) {
                            Ok(read_cache_info) => {
                                if *cache_info != read_cache_info {
                                    return Self::OutOfDate;
                                }
                            }
                            Err(err) => {
                                debug!(
                                    "Failed to read cached requirement for: {distribution} ({err})"
                                );
                                return Self::CacheInvalid;
                            }
                        }
                    }
                }
            }
            RequirementSource::GitDirectory {
                url: _,
                git: requested_git,
                subdirectory: requested_subdirectory,
            } => {
                let InstalledDistKind::Url(InstalledDirectUrlDist { origin, .. }) =
                    &distribution.kind
                else {
                    return Self::Mismatch;
                };
                let DirectUrl::VcsUrl {
                    url: installed_vcs,
                    subdirectory: installed_subdirectory,
                    path: None,
                } = &origin.metadata
                else {
                    return Self::Mismatch;
                };

                let VcsInfo {
                    vcs: VcsKind::Git,
                    requested_revision: _,
                    commit_id: installed_precise,
                    git_lfs: installed_git_lfs,
                } = installed_vcs.vcs_info()
                else {
                    return Self::Mismatch;
                };
                let installed_url = installed_vcs.url();

                if requested_subdirectory.as_deref().map(locked_subdirectory)
                    != installed_subdirectory.as_deref().map(locked_subdirectory)
                {
                    debug!(
                        "Subdirectory mismatch: {:?} vs. {:?}",
                        installed_subdirectory, requested_subdirectory
                    );
                    return Self::Mismatch;
                }

                let requested_git_lfs = requested_git.lfs();
                let installed_git_lfs = installed_git_lfs.map(GitLfs::from).unwrap_or_default();
                if requested_git_lfs != installed_git_lfs {
                    debug!(
                        "Git LFS mismatch: {} (installed) vs. {} (requested)",
                        installed_git_lfs, requested_git_lfs,
                    );
                    return Self::Mismatch;
                }

                let Some(installed_transport) = installed_url.as_str().strip_prefix("git+") else {
                    return Self::Mismatch;
                };
                if !GitUpstreamUrl::parse(installed_transport)
                    .is_ok_and(|installed_url| installed_url == *requested_git.repository())
                {
                    debug!(
                        "Repository mismatch: {:?} vs. {:?}",
                        installed_url,
                        requested_git.url()
                    );
                    return Self::Mismatch;
                }

                if !installed_precise
                    .as_deref()
                    .zip(requested_git.precise())
                    .is_some_and(|(installed, requested)| {
                        installed.eq_ignore_ascii_case(requested.as_str())
                    })
                {
                    debug!(
                        "Precise mismatch: {:?} vs. {:?}",
                        installed_precise,
                        requested_git.precise()
                    );
                    return Self::OutOfDate;
                }
            }
            RequirementSource::GitPath {
                url: _,
                git: requested_git,
                install_path: requested_path,
                ext: _,
            } => {
                let InstalledDistKind::Url(InstalledDirectUrlDist { origin, .. }) =
                    &distribution.kind
                else {
                    return Self::Mismatch;
                };
                let DirectUrl::VcsUrl {
                    url: installed_vcs,
                    subdirectory: None,
                    path: Some(installed_path),
                } = &origin.metadata
                else {
                    return Self::Mismatch;
                };

                let VcsInfo {
                    vcs: VcsKind::Git,
                    requested_revision: _,
                    commit_id: installed_precise,
                    git_lfs: installed_git_lfs,
                } = installed_vcs.vcs_info()
                else {
                    return Self::Mismatch;
                };
                let installed_url = installed_vcs.url();

                if requested_path != installed_path {
                    debug!(
                        "Path mismatch: {:?} vs. {:?}",
                        installed_path, requested_path
                    );
                    return Self::Mismatch;
                }

                let requested_git_lfs = requested_git.lfs();
                let installed_git_lfs = installed_git_lfs.map(GitLfs::from).unwrap_or_default();
                if requested_git_lfs != installed_git_lfs {
                    debug!(
                        "Git LFS mismatch: {} (installed) vs. {} (requested)",
                        installed_git_lfs, requested_git_lfs,
                    );
                    return Self::Mismatch;
                }

                let Some(installed_transport) = installed_url.as_str().strip_prefix("git+") else {
                    return Self::Mismatch;
                };
                if !GitUpstreamUrl::parse(installed_transport)
                    .is_ok_and(|installed_url| installed_url == *requested_git.repository())
                {
                    debug!(
                        "Repository mismatch: {:?} vs. {:?}",
                        installed_url,
                        requested_git.url()
                    );
                    return Self::Mismatch;
                }

                if !installed_precise
                    .as_deref()
                    .zip(requested_git.precise())
                    .is_some_and(|(installed, requested)| {
                        installed.eq_ignore_ascii_case(requested.as_str())
                    })
                {
                    debug!(
                        "Precise mismatch: {:?} vs. {:?}",
                        installed_precise,
                        requested_git.precise()
                    );
                    return Self::OutOfDate;
                }
            }
            RequirementSource::Path {
                install_path: requested_path,
                ext: _,
                url,
            } => {
                let InstalledDistKind::Url(InstalledDirectUrlDist {
                    origin, cache_info, ..
                }) = &distribution.kind
                else {
                    return Self::Mismatch;
                };
                let DirectUrl::ArchiveUrl {
                    url: installed_url,
                    archive_info: _,
                    subdirectory: None,
                } = &origin.metadata
                else {
                    return Self::Mismatch;
                };

                let Ok(installed_path) = installed_url.to_file_path() else {
                    return Self::Mismatch;
                };

                if !(**requested_path == installed_path
                    || is_same_file(requested_path, &installed_path).unwrap_or(false))
                {
                    trace!(
                        "Path mismatch: {:?} vs. {:?}",
                        debug_location(requested_path, url.redacted_path_url()),
                        debug_location(&installed_path, origin.url.redacted_path_url()),
                    );
                    return Self::Mismatch;
                }

                if matches!(comparison, SourceComparison::Origin) {
                    return Self::Satisfied;
                }
                let Some(cache_info) = cache_info.as_ref() else {
                    return Self::OutOfDate;
                };
                match CacheInfo::from_path(CacheSource::new(
                    requested_path,
                    url.redacted_path_url(),
                )) {
                    Ok(read_cache_info) => {
                        if *cache_info != read_cache_info {
                            return Self::OutOfDate;
                        }
                    }
                    Err(err) => {
                        debug!("Failed to read cached requirement for: {distribution} ({err})");
                        return Self::CacheInvalid;
                    }
                }
            }
            RequirementSource::Directory {
                install_path: requested_path,
                editable: requested_editable,
                r#virtual: _,
                url,
            } => {
                let InstalledDistKind::Url(InstalledDirectUrlDist {
                    origin,
                    editable: installed_editable,
                    cache_info,
                    ..
                }) = &distribution.kind
                else {
                    return Self::Mismatch;
                };
                let DirectUrl::LocalDirectory {
                    url: installed_url,
                    dir_info: _,
                    subdirectory: None,
                } = &origin.metadata
                else {
                    return Self::Mismatch;
                };

                let requested_editable = requested_editable.unwrap_or_default();
                if requested_editable != *installed_editable {
                    trace!("Editable mismatch: {requested_editable} vs. {installed_editable}");
                    return Self::Mismatch;
                }

                let Ok(installed_path) = installed_url.to_file_path() else {
                    return Self::Mismatch;
                };

                if !(**requested_path == installed_path
                    || is_same_file(requested_path, &installed_path).unwrap_or(false))
                {
                    trace!(
                        "Path mismatch: {:?} vs. {:?}",
                        debug_location(requested_path, url.redacted_path_url()),
                        debug_location(&installed_path, origin.url.redacted_path_url()),
                    );
                    return Self::Mismatch;
                }

                if matches!(comparison, SourceComparison::Origin) {
                    return Self::Satisfied;
                }
                let Some(cache_info) = cache_info.as_ref() else {
                    return Self::OutOfDate;
                };
                match CacheInfo::from_path(CacheSource::new(
                    requested_path,
                    url.redacted_path_url(),
                )) {
                    Ok(read_cache_info) => {
                        if *cache_info != read_cache_info {
                            return Self::OutOfDate;
                        }
                    }
                    Err(err) => {
                        debug!("Failed to read cached requirement for: {distribution} ({err})");
                        return Self::CacheInvalid;
                    }
                }
            }
        }

        Self::Satisfied
    }
}

/// Determine the [`ConfigSettings`] for the given package name.
fn config_settings_for<'settings>(
    name: &PackageName,
    config_settings: &'settings ConfigSettings,
    config_settings_package: &PackageConfigSettings,
) -> Cow<'settings, ConfigSettings> {
    if let Some(package_settings) = config_settings_package.get(name) {
        Cow::Owned(package_settings.clone().merge(config_settings.clone()))
    } else {
        Cow::Borrowed(config_settings)
    }
}

/// Determine the extra build requirements for the given package name.
fn extra_build_requires_for<'settings>(
    name: &PackageName,
    extra_build_requires: &'settings ExtraBuildRequires,
) -> &'settings [ExtraBuildRequirement] {
    extra_build_requires
        .get(name)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Determine the extra build variables for the given package name.
fn extra_build_variables_for<'settings>(
    name: &PackageName,
    extra_build_variables: &'settings ExtraBuildVariables,
) -> Option<&'settings BuildVariables> {
    extra_build_variables.get(name)
}

/// Generate a hint for explaining tag compatibility issues.
// TODO(zanieb): We should refactor this to share logic with `generate_wheel_compatibility_hint`
fn generate_dist_compatibility_hint(wheel_tags: &ExpandedTags, tags: &Tags) -> Option<String> {
    let TagCompatibility::Incompatible(incompatible_tag) = wheel_tags.compatibility(tags) else {
        return None;
    };

    match incompatible_tag {
        IncompatibleTag::Python => {
            let wheel_tags = wheel_tags.python_tags();
            let current_tag = tags.python_tag();

            if let Some(current) = current_tag {
                let message = if let Some(pretty) = current.pretty() {
                    format!("{pretty} (`{current}`)")
                } else {
                    format!("`{current}`")
                };

                Some(format!(
                    "The distribution is compatible with {}, but you're using {}",
                    wheel_tags
                        .map(|tag| if let Some(pretty) = tag.pretty() {
                            format!("{pretty} (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    message
                ))
            } else {
                Some(format!(
                    "The distribution requires {}",
                    wheel_tags
                        .map(|tag| if let Some(pretty) = tag.pretty() {
                            format!("{pretty} (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        }
        IncompatibleTag::FreethreadedAbi => {
            let wheel_abi = wheel_tags
                .abi_tags()
                .map(|tag| match tag {
                    AbiTag::Abi3 => format!("the stable ABI (`{tag}`)"),
                    _ => {
                        if let Some(pretty) = tag.pretty() {
                            format!("the {pretty} ABI (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        }
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let current = if let Some(current) = tags.abi_tag() {
                if let Some(pretty) = current.pretty() {
                    format!("{pretty} (`{current}`)")
                } else {
                    format!("`{current}`")
                }
            } else {
                "free-threaded Python".to_string()
            };
            Some(format!(
                "You're using {current}, but the distribution was built for {wheel_abi}, which requires a GIL-enabled interpreter"
            ))
        }
        IncompatibleTag::Abi => {
            let wheel_tags = wheel_tags.abi_tags();
            let current_tag = tags.abi_tag();
            if let Some(current) = current_tag {
                let message = if let Some(pretty) = current.pretty() {
                    format!("{pretty} (`{current}`)")
                } else {
                    format!("`{current}`")
                };
                Some(format!(
                    "The distribution is compatible with {}, but you're using {}",
                    wheel_tags
                        .map(|tag| if let Some(pretty) = tag.pretty() {
                            format!("{pretty} (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    message
                ))
            } else {
                Some(format!(
                    "The distribution requires {}",
                    wheel_tags
                        .map(|tag| if let Some(pretty) = tag.pretty() {
                            format!("{pretty} (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        }
        IncompatibleTag::Platform => {
            let wheel_tags = wheel_tags.platform_tags();
            let current_tag = tags.platform_tag();

            if let Some(current) = current_tag {
                let message = if let Some(pretty) = current.pretty() {
                    format!("{pretty} (`{current}`)")
                } else {
                    format!("`{current}`")
                };
                Some(format!(
                    "The distribution is compatible with {}, but you're on {}",
                    wheel_tags
                        .map(|tag| if let Some(pretty) = tag.pretty() {
                            format!("{pretty} (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    message
                ))
            } else {
                Some(format!(
                    "The distribution requires {}",
                    wheel_tags
                        .map(|tag| if let Some(pretty) = tag.pretty() {
                            format!("{pretty} (`{tag}`)")
                        } else {
                            format!("`{tag}`")
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        }
        _ => None,
    }
}
