use std::borrow::Cow;
use std::fmt::Display;
use std::path::Path;

use itertools::Itertools;

use uv_distribution_types::{
    DistributionMetadata, Name, RequiresPython, ResolvedDist, SimplifiedMarkerTree, Verbatim,
    VersionOrUrlRef, format_requirement_path,
};
use uv_normalize::{ExtraName, PackageName};
use uv_pep440::Version;
use uv_pep508::{MarkerTree, Scheme, VerbatimUrl, expand_env_vars, split_scheme};
use uv_pypi_types::{HashDigest, ParsedUrl};

use crate::resolution::AnnotatedDist;

/// Render a local dependency as an unnamed requirement when its input denotes a path.
fn unnamed_local_requirement(url: &VerbatimUrl, editable: bool) -> Option<Cow<'_, str>> {
    let given = url.verbatim();
    let Some((scheme, path)) = split_scheme(&given)
        .and_then(|(scheme, path)| Scheme::parse(scheme).map(|scheme| (scheme, path)))
    else {
        return Some(render_local_path(url, given, editable));
    };
    let Scheme::File = scheme else {
        return None;
    };
    if editable {
        return None;
    }
    // A relative `file://vendor` can be written as `./vendor`. Absolute URLs
    // and explicit `file:./vendor` inputs already have a URL representation.
    let path = path.strip_prefix("//")?;
    // A variable can supply an authority or a root after the URL prefix.
    let expanded = expand_env_vars(path);
    if expanded.starts_with("localhost/")
        || path.starts_with("${PROJECT_ROOT}")
        || Path::new(expanded.as_ref()).has_root()
    {
        return None;
    }
    // Percent escapes and variables that expand to URL syntax require a file URL.
    if path.contains('%') || url.has_expanded_vars() {
        return Some(Cow::Owned(format!("file:{path}")));
    }
    Some(render_local_path(url, Cow::Owned(path.to_string()), false))
}

fn render_local_path<'a>(url: &VerbatimUrl, given: Cow<'a, str>, editable: bool) -> Cow<'a, str> {
    if url.scheme() != "file" || url.has_expanded_vars() {
        return given;
    }
    // The fragment in a path requirement can carry a hash. A path from
    // `tool.uv.sources` can contain a literal `#` in its filename.
    let (path, fragment) = url
        .fragment()
        .and_then(|_| given.split_once('#'))
        .map_or((given.as_ref(), None), |(path, fragment)| {
            (path, Some(fragment))
        });
    let path = Path::new(path);
    // A drive-less rooted path takes its drive from the project directory.
    let resolved = if path.has_root() && !path.is_absolute() {
        url.to_file_path().ok()
    } else {
        None
    };
    let path = resolved.as_deref().unwrap_or(path);
    if let Some(mut escaped) = rebase_requirement_path(url, path, editable)
        .or_else(|| format_requirement_path(path, editable))
    {
        if let Some(fragment) = fragment {
            escaped.push('#');
            escaped.push_str(fragment);
        }
        Cow::Owned(escaped)
    } else {
        given
    }
}

/// A path declared in a dependency's `pyproject.toml` uses that project's directory
/// as its base. Installers interpret a requirements file's paths from the working directory.
fn rebase_requirement_path(url: &VerbatimUrl, path: &Path, editable: bool) -> Option<String> {
    if path.has_root() {
        return None;
    }
    let cwd = std::env::current_dir().ok()?;
    let resolved = url.to_file_path().ok()?;
    if uv_fs::normalize_path(cwd.join(path)).as_ref() == resolved {
        return None;
    }
    let path = uv_fs::relative_to(&resolved, cwd).unwrap_or(resolved);
    Some(
        format_requirement_path(&path, editable)
            .unwrap_or_else(|| uv_fs::PortablePath::from(&path).to_string()),
    )
}

/// A pinned Git source cannot be written as a requirement using its variable references.
#[derive(Debug, thiserror::Error)]
#[error(
    "Cannot pin the repository for `{0}` in `requirements.txt` with the supplied environment variables. Use an explicit Git URL and percent-encode delimiters in the repository path."
)]
pub struct UnpinnableGitRequirement(PackageName);

#[derive(Debug, Clone)]
/// A pinned package with its resolved distribution and all the extras that were pinned for it.
pub(crate) struct RequirementsTxtDist<'dist> {
    pub(super) dist: &'dist ResolvedDist,
    pub(super) version: &'dist Version,
    pub(super) hashes: &'dist [HashDigest],
    pub(super) markers: MarkerTree,
    pub(super) extras: Vec<ExtraName>,
}

impl<'dist> RequirementsTxtDist<'dist> {
    /// A variable can supply a URL delimiter that moves the commit into a
    /// query or fragment. Check the expanded template against the source being pinned.
    pub(super) fn validate_git_template(&self) -> Result<(), UnpinnableGitRequirement> {
        let VersionOrUrlRef::Url(url) = self.dist.version_or_url() else {
            return Ok(());
        };
        if !url.scheme().starts_with("git+") {
            return Ok(());
        }
        let Some(given) = url.given().filter(|given| given.contains("${")) else {
            return Ok(());
        };
        let actual = VerbatimUrl::parse_url(expand_env_vars(given))
            .ok()
            .and_then(|url| ParsedUrl::try_from(url.into_url()).ok());
        if !ParsedUrl::try_from(url.to_url()).is_ok_and(|expected| actual == Some(expected)) {
            return Err(UnpinnableGitRequirement(self.name().clone()));
        }
        Ok(())
    }

    /// Convert the [`RequirementsTxtDist`] to a requirement that adheres to the `requirements.txt`
    /// format.
    ///
    /// This typically results in a PEP 508 representation of the requirement, but will write an
    /// unnamed requirement for relative paths, which can't be represented with PEP 508 (but are
    /// supported in `requirements.txt`).
    pub(crate) fn to_requirements_txt(
        &self,
        requires_python: &RequiresPython,
        include_markers: bool,
    ) -> Cow<'_, str> {
        // If the URL is editable, write it as an editable requirement.
        if self.dist.is_editable() {
            if let VersionOrUrlRef::Url(url) = self.dist.version_or_url() {
                let given = unnamed_local_requirement(url, true).unwrap_or_else(|| url.verbatim());
                return Cow::Owned(format!("-e {given}"));
            }
        }

        // If the URL is not _definitively_ a `file://` URL, write it as a relative path.
        if self.dist.is_local() {
            if let VersionOrUrlRef::Url(url) = self.dist.version_or_url() {
                let given = unnamed_local_requirement(url, false);
                // A named file requirement ending in `.git` denotes a repository.
                // Keep a resolved local directory unnamed.
                let given =
                    given.or_else(|| ParsedUrl::has_git_extension(url).then(|| url.verbatim()));
                if let Some(given) = given {
                    return if let Some(markers) =
                        SimplifiedMarkerTree::new(requires_python, self.markers)
                            .try_to_string()
                            .filter(|_| include_markers)
                    {
                        Cow::Owned(format!("{given} ; {markers}"))
                    } else {
                        given
                    };
                }
            }
        }

        if self.extras.is_empty() {
            if let Some(markers) = SimplifiedMarkerTree::new(requires_python, self.markers)
                .try_to_string()
                .filter(|_| include_markers)
            {
                Cow::Owned(format!("{} ; {}", self.dist.verbatim(), markers))
            } else {
                self.dist.verbatim()
            }
        } else {
            let mut extras = self.extras.clone();
            extras.sort_unstable();
            extras.dedup();
            if let Some(markers) = SimplifiedMarkerTree::new(requires_python, self.markers)
                .try_to_string()
                .filter(|_| include_markers)
            {
                Cow::Owned(format!(
                    "{}[{}]{} ; {}",
                    self.name(),
                    extras.into_iter().join(", "),
                    self.version_or_url().verbatim(),
                    markers,
                ))
            } else {
                Cow::Owned(format!(
                    "{}[{}]{}",
                    self.name(),
                    extras.into_iter().join(", "),
                    self.version_or_url().verbatim()
                ))
            }
        }
    }

    /// Convert the [`RequirementsTxtDist`] to a comparator that can be used to sort the requirements
    /// in a `requirements.txt` file.
    pub(crate) fn to_comparator(&self) -> RequirementsTxtComparator<'_> {
        if self.dist.is_editable() {
            if let VersionOrUrlRef::Url(url) = self.dist.version_or_url() {
                return RequirementsTxtComparator::Url(url.verbatim());
            }
        }

        if let VersionOrUrlRef::Url(url) = self.version_or_url() {
            RequirementsTxtComparator::Name {
                name: self.name(),
                version: self.version,
                url: Some(url.verbatim()),
                extras: &self.extras,
            }
        } else {
            RequirementsTxtComparator::Name {
                name: self.name(),
                version: self.version,
                url: None,
                extras: &self.extras,
            }
        }
    }

    pub(crate) fn from_annotated_dist(annotated: &'dist AnnotatedDist) -> Self {
        assert!(
            annotated.marker.conflict().is_true(),
            "found dist {annotated} with non-trivial conflicting marker {marker:?}, \
             which cannot be represented in a `requirements.txt` format",
            marker = annotated.marker,
        );
        Self {
            dist: &annotated.dist,
            version: &annotated.version,
            hashes: annotated.hashes.as_slice(),
            // OK because we've asserted above that this dist
            // does not have a non-trivial conflicting marker
            // that we would otherwise need to care about.
            markers: annotated.marker.combined(),
            extras: if let Some(extra) = annotated.kind.extra().cloned() {
                vec![extra]
            } else {
                vec![]
            },
        }
    }
}

/// A comparator for sorting requirements in a `requirements.txt` file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RequirementsTxtComparator<'a> {
    /// Sort by URL for editable requirements.
    Url(Cow<'a, str>),
    /// In universal mode, we can have multiple versions for a package, so we track the version and
    /// the URL (for non-index packages) to have a stable sort for those, too.
    Name {
        name: &'a PackageName,
        version: &'a Version,
        url: Option<Cow<'a, str>>,
        extras: &'a [ExtraName],
    },
}

impl Name for RequirementsTxtDist<'_> {
    fn name(&self) -> &PackageName {
        self.dist.name()
    }
}

impl DistributionMetadata for RequirementsTxtDist<'_> {
    fn version_or_url(&self) -> VersionOrUrlRef<'_> {
        self.dist.version_or_url()
    }
}

impl Display for RequirementsTxtDist<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Display::fmt(&self.dist, f)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::borrow::Cow;
    use std::path::Path;
    use uv_pep508::{Pep508Url, VerbatimUrl};

    #[test]
    fn escaped_drive_rooted_path() {
        let path = "/packages/demo;local";
        let url = VerbatimUrl::from_path(path, Path::new(r"D:\project")).unwrap();
        let escaped = super::render_local_path(&url, Cow::Borrowed(path), false);
        assert_eq!(escaped, "file:///D:/packages/demo%3Blocal");
        let parsed =
            <VerbatimUrl as Pep508Url>::parse_url(&escaped, Some(Path::new(r"C:\work"))).unwrap();
        assert_eq!(url.to_file_path(), parsed.to_file_path());
    }
}
