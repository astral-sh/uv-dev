use std::fmt::{self, Display};
use std::path::Path;

use itertools::Itertools;
use uv_fs::PortablePathBuf;
use uv_git_types::{GitOid, GitReference, GitUrl};
use uv_normalize::{ExtraName, GroupName, PackageName};
use uv_pep440::VersionSpecifiers;
use uv_pypi_types::VerbatimParsedUrl;
use uv_redacted::{ReportUrl, SafeUrl};

use crate::{Requirement, RequirementSource};

/// A requirement and its source for command output.
#[derive(Debug)]
pub struct RequirementReport {
    name: PackageName,
    extras: Box<[ExtraName]>,
    groups: Box<[GroupName]>,
    marker: Option<String>,
    source: RequirementSourceReport,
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
                    specifier, index, ..
                } => RequirementSourceReport::Registry {
                    specifier: specifier.clone(),
                    index: index.as_ref().map(|index| index.url.url().to_report_url()),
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
                    git, subdirectory, ..
                } => RequirementSourceReport::git(git, subdirectory.as_deref(), None),
                RequirementSource::GitPath {
                    git, install_path, ..
                } => RequirementSourceReport::git(git, None, Some(install_path)),
                RequirementSource::Path { install_path, .. } => RequirementSourceReport::Path {
                    path: install_path.as_ref().into(),
                },
                RequirementSource::Directory {
                    install_path,
                    editable,
                    r#virtual,
                    ..
                } => RequirementSourceReport::Directory {
                    path: install_path.as_ref().into(),
                    editable: editable.unwrap_or_default(),
                    r#virtual: r#virtual.unwrap_or_default(),
                },
            },
        }
    }
}

#[derive(Debug)]
enum RequirementSourceReport {
    Registry {
        specifier: VersionSpecifiers,
        index: Option<ReportUrl>,
    },
    Url {
        url: ReportUrl,
        subdirectory: Option<PortablePathBuf>,
    },
    Git {
        url: ReportUrl,
        reference: GitReference,
        commit: Option<GitOid>,
        subdirectory: Option<PortablePathBuf>,
        path: Option<PortablePathBuf>,
        lfs: bool,
    },
    Path {
        path: PortablePathBuf,
    },
    Directory {
        path: PortablePathBuf,
        editable: bool,
        r#virtual: bool,
    },
}

impl RequirementSourceReport {
    fn git(git: &GitUrl, subdirectory: Option<&Path>, path: Option<&Path>) -> Self {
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
            RequirementSourceReport::Registry { specifier, index } => {
                write!(f, "{specifier}")?;
                if let Some(index) = index {
                    write!(f, " (index: {index})")?;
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
            RequirementSourceReport::Path { path } => write_local_source(f, path)?,
            RequirementSourceReport::Directory {
                path,
                editable,
                r#virtual,
            } => {
                write_local_source(f, path)?;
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

fn write_local_source(f: &mut fmt::Formatter<'_>, path: &PortablePathBuf) -> fmt::Result {
    if let Ok(url) = SafeUrl::from_file_path(path) {
        write!(f, " @ {url}")
    } else {
        write!(f, " @ {path}")
    }
}
