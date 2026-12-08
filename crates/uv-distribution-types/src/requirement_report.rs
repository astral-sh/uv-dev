use std::fmt::{self, Display};
use std::path::Path;

use itertools::Itertools;
use serde::Serialize;
use uv_fs::{PortablePathBuf, Simplified};
use uv_git_types::{GitOid, GitReference, GitUrl};
use uv_normalize::{ExtraName, GroupName, PackageName};
use uv_pep440::VersionSpecifiers;
use uv_pypi_types::{ConflictItem, ConflictKind, VerbatimParsedUrl};
use uv_redacted::{ReportUrl, SafeUrl};

use crate::{InstalledDist, InstalledDistKind, Requirement, RequirementSource};

/// A requirement and its source for command output.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct RequirementReport {
    name: PackageName,
    #[serde(skip_serializing_if = "<[ExtraName]>::is_empty")]
    #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
    extras: Box<[ExtraName]>,
    #[serde(skip_serializing_if = "<[GroupName]>::is_empty")]
    #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
    groups: Box<[GroupName]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    marker: Option<String>,
    source: RequirementSourceReport,
}

/// The project, extra, or group that activates a registry source.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(untagged)]
enum RegistryScope {
    Project {
        package: PackageName,
    },
    Extra {
        package: PackageName,
        extra: ExtraName,
    },
    Group {
        package: PackageName,
        group: GroupName,
    },
}

impl Display for RegistryScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project { package } => write!(f, "{package}"),
            Self::Extra { package, extra } => write!(f, "{package}[{extra}]"),
            Self::Group { package, group } => write!(f, "{package}:{group}"),
        }
    }
}

impl From<&ConflictItem> for RegistryScope {
    fn from(item: &ConflictItem) -> Self {
        let package = item.package().clone();
        match item.kind() {
            ConflictKind::Project => Self::Project { package },
            ConflictKind::Extra(extra) => Self::Extra {
                package,
                extra: extra.clone(),
            },
            ConflictKind::Group(group) => Self::Group {
                package,
                group: group.clone(),
            },
        }
    }
}

impl From<&uv_pep508::Requirement<VerbatimParsedUrl>> for RequirementReport {
    fn from(requirement: &uv_pep508::Requirement<VerbatimParsedUrl>) -> Self {
        Self::from(&Requirement::from(requirement.clone()))
    }
}

impl From<&Requirement> for RequirementReport {
    fn from(requirement: &Requirement) -> Self {
        Self {
            name: requirement.name.clone(),
            extras: requirement.extras.clone(),
            groups: requirement.groups.clone(),
            marker: requirement.marker.try_to_string(),
            source: match &requirement.source {
                RequirementSource::Registry {
                    specifier,
                    index,
                    conflict,
                } => RequirementSourceReport::Registry {
                    specifier: specifier.clone(),
                    index: index.as_ref().map(|index| index.url.url().to_report_url()),
                    scope: conflict.as_ref().map(RegistryScope::from),
                },
                RequirementSource::Url {
                    location,
                    subdirectory,
                    ..
                } => RequirementSourceReport::Url {
                    url: location.as_url().to_report_url(),
                    subdirectory: subdirectory.as_deref().map(PortablePathBuf::from),
                },
                RequirementSource::GitDirectory {
                    git,
                    subdirectory,
                    url,
                } => RequirementSourceReport::git(
                    git,
                    url.file_url_for_report(),
                    subdirectory.as_deref(),
                    None,
                ),
                RequirementSource::GitPath {
                    git,
                    install_path,
                    url,
                    ..
                } => RequirementSourceReport::git(
                    git,
                    url.file_url_for_report(),
                    None,
                    Some(install_path),
                ),
                RequirementSource::Path {
                    install_path, url, ..
                } => RequirementSourceReport::Path {
                    location: LocalSourceLocation::new(install_path, url.file_url_for_report()),
                },
                RequirementSource::Directory {
                    install_path,
                    editable,
                    r#virtual,
                    url,
                } => RequirementSourceReport::Directory {
                    location: LocalSourceLocation::new(install_path, url.file_url_for_report()),
                    editable: editable.unwrap_or_default(),
                    r#virtual: r#virtual.unwrap_or_default(),
                },
            },
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum RequirementSourceReport {
    Registry {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        specifier: VersionSpecifiers,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        index: Option<ReportUrl>,
        #[serde(skip_serializing_if = "Option::is_none")]
        scope: Option<RegistryScope>,
    },
    Url {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: ReportUrl,
        #[serde(skip_serializing_if = "Option::is_none")]
        subdirectory: Option<PortablePathBuf>,
    },
    #[cfg_attr(feature = "schemars", schemars(extend("dependentSchemas" = {"path": {"properties": {"subdirectory": false}}})))]
    Git {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: ReportUrl,
        reference: GitReference,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        commit: Option<GitOid>,
        #[serde(skip_serializing_if = "Option::is_none")]
        subdirectory: Option<PortablePathBuf>,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<PortablePathBuf>,
        lfs: bool,
    },
    Path {
        #[serde(flatten)]
        location: LocalSourceLocation,
    },
    Directory {
        #[serde(flatten)]
        location: LocalSourceLocation,
        editable: bool,
        r#virtual: bool,
    },
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum LocalSourceLocation {
    /// Resolved filesystem path.
    #[cfg_attr(feature = "schemars", schemars(transform = omit_alternative("url")))]
    Path(PortablePathBuf),
    /// Declared file URL with the query removed when the path would disclose its parameters.
    #[cfg_attr(feature = "schemars", schemars(transform = omit_alternative("path")))]
    Url(
        #[cfg_attr(feature = "schemars", schemars(with = "String", extend("pattern" = "^file://[^?#]*$")))]
        ReportUrl,
    ),
}

/// Explicitly exclude the other property so generated clients can narrow a flattened
/// externally tagged enum by checking which property is present.
#[cfg(feature = "schemars")]
pub fn omit_alternative(name: &'static str) -> impl Fn(&mut schemars::Schema) {
    move |schema| {
        schema
            .get_mut("properties")
            .expect("an externally tagged variant has properties")[name] = false.into();
    }
}

impl LocalSourceLocation {
    fn new(path: &Path, url: Option<ReportUrl>) -> Self {
        match url {
            Some(url) => Self::Url(url),
            None => Self::Path(PortablePathBuf::from(path)),
        }
    }

    /// Report the installed editable project using a protected declaration for the same directory.
    pub fn editable_project(dist: &InstalledDist, requirements: &[Requirement]) -> Option<Self> {
        let path = dist.as_editable()?.to_file_path().ok()?;
        let declared = requirements.iter().find_map(|req| match &req.source {
            RequirementSource::Directory {
                install_path, url, ..
            } if install_path.simplified() == path.simplified() => url.file_url_for_report(),
            _ => None,
        });
        let installed = || match &dist.kind {
            InstalledDistKind::Url(dist) => dist.origin.url.file_url_for_report(),
            _ => None,
        };
        Some(Self::new(&path, declared.or_else(installed)))
    }
}

impl RequirementSourceReport {
    fn git(
        git: &GitUrl,
        file_url: Option<ReportUrl>,
        subdirectory: Option<&Path>,
        path: Option<&Path>,
    ) -> Self {
        let git = git.for_report(file_url);
        Self::Git {
            url: git.url().to_report_url(),
            reference: git.reference().clone(),
            commit: git.resolved_commit(),
            subdirectory: subdirectory.map(PortablePathBuf::from),
            path: path.map(PortablePathBuf::from),
            lfs: git.lfs().enabled(),
        }
    }
}

impl Display for RequirementReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        if !self.extras.is_empty() {
            write!(f, "[{}]", self.extras.iter().format(","))?;
        }

        match &self.source {
            RequirementSourceReport::Registry {
                specifier,
                index,
                scope,
            } => {
                write!(f, "{specifier}")?;
                if let Some(index) = index {
                    write!(f, " (index: {index})")?;
                }
                if let Some(scope) = scope {
                    write!(f, " (for {scope})")?;
                }
            }
            RequirementSourceReport::Url { url, subdirectory } => {
                let mut url = url.as_url().clone();
                if let Some(subdirectory) = subdirectory {
                    url.set_fragment(Some(&format!("subdirectory={subdirectory}")));
                }
                write!(f, " @ {url}")?;
            }
            RequirementSourceReport::Git {
                url,
                reference,
                commit,
                subdirectory,
                path,
                lfs,
            } => {
                let mut url = url.as_url().clone();
                if let Some(reference) = reference.as_url_rev() {
                    url.set_path(&format!("{}@{reference}", url.path()));
                }
                let mut fields = Vec::new();
                if let Some(subdirectory) = subdirectory {
                    fields.push(format!("subdirectory={subdirectory}"));
                }
                if let Some(path) = path {
                    fields.push(format!("path={path}"));
                }
                if *lfs {
                    fields.push("lfs=true".to_string());
                }
                if !fields.is_empty() {
                    url.set_fragment(Some(&fields.join("&")));
                }
                write!(f, " @ git+{url}")?;
                match reference {
                    GitReference::Branch(_) => write!(f, " (branch)")?,
                    GitReference::Tag(_) => write!(f, " (tag)")?,
                    GitReference::BranchOrTag(_)
                    | GitReference::BranchOrTagOrCommit(_)
                    | GitReference::NamedRef(_)
                    | GitReference::Commit(_)
                    | GitReference::DefaultBranch => {}
                }
                if let Some(commit) = commit {
                    write!(f, " (commit: {commit})")?;
                }
            }
            RequirementSourceReport::Path { location } => write!(f, " @ {location}")?,
            RequirementSourceReport::Directory {
                location,
                editable,
                r#virtual,
            } => {
                write!(f, " @ {location}")?;
                if *editable {
                    write!(f, " (editable)")?;
                }
                if *r#virtual {
                    write!(f, " (virtual)")?;
                }
            }
        }

        if !self.groups.is_empty() {
            write!(f, " (groups: {})", self.groups.iter().format(", "))?;
        }
        if let Some(marker) = &self.marker {
            write!(f, " ; {marker}")?;
        }
        Ok(())
    }
}

impl Display for LocalSourceLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(path) => match SafeUrl::from_file_path(path) {
                Ok(url) => url.fmt(f),
                Err(()) => path.fmt(f),
            },
            Self::Url(url) => url.fmt(f),
        }
    }
}
