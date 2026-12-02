use std::path::Path;

use serde::{Serialize, Serializer};
use uv_distribution_types::{Requirement, RequirementSource};
use uv_fs::PortablePathBuf;
use uv_git_types::{GitOid, GitReference, GitUrl};
use uv_normalize::{ExtraName, GroupName, PackageName};
use uv_pep440::VersionSpecifiers;
use uv_redacted::{SafeUrl, policy::Stripped};

#[derive(Serialize)]
struct RequirementsReport<'a> {
    requirement: Option<RequirementReport<'a>>,
    with: Vec<RequirementReport<'a>>,
}

pub(super) fn serialize<S: Serializer>(
    requirements: &[Requirement],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut requirements = requirements.iter().map(RequirementReport::from);
    RequirementsReport {
        requirement: requirements.next(),
        with: requirements.collect(),
    }
    .serialize(serializer)
}

#[derive(Serialize)]
struct RequirementReport<'a> {
    name: &'a PackageName,
    #[serde(skip_serializing_if = "<[ExtraName]>::is_empty")]
    extras: &'a [ExtraName],
    #[serde(skip_serializing_if = "<[GroupName]>::is_empty")]
    groups: &'a [GroupName],
    #[serde(skip_serializing_if = "Option::is_none")]
    marker: Option<String>,
    source: SourceReport<'a>,
}

impl<'a> From<&'a Requirement> for RequirementReport<'a> {
    fn from(requirement: &'a Requirement) -> Self {
        Self {
            name: &requirement.name,
            extras: &requirement.extras,
            groups: &requirement.groups,
            marker: requirement.marker.try_to_string(),
            source: match &requirement.source {
                RequirementSource::Registry {
                    specifier, index, ..
                } => SourceReport::Registry {
                    specifier,
                    index: index.as_ref().map(|index| report_url(index.url.url())),
                },
                RequirementSource::Url {
                    location,
                    subdirectory,
                    ..
                } => SourceReport::Url {
                    url: report_url(location.as_url()),
                    subdirectory: subdirectory.as_deref().map(PortablePathBuf::from),
                },
                RequirementSource::GitDirectory {
                    git, subdirectory, ..
                } => SourceReport::git(git, subdirectory.as_deref(), None),
                RequirementSource::GitPath {
                    git, install_path, ..
                } => SourceReport::git(git, None, Some(install_path)),
                RequirementSource::Path { install_path, .. } => SourceReport::Path {
                    path: install_path.as_ref().into(),
                },
                RequirementSource::Directory {
                    install_path,
                    editable,
                    r#virtual,
                    ..
                } => SourceReport::Directory {
                    path: install_path.as_ref().into(),
                    editable: editable.unwrap_or_default(),
                    r#virtual: r#virtual.unwrap_or_default(),
                },
            },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum SourceReport<'a> {
    Registry {
        specifier: &'a VersionSpecifiers,
        #[serde(skip_serializing_if = "Option::is_none")]
        index: Option<SafeUrl<Stripped>>,
    },
    Url {
        url: SafeUrl<Stripped>,
        #[serde(skip_serializing_if = "Option::is_none")]
        subdirectory: Option<PortablePathBuf>,
    },
    Git {
        url: SafeUrl<Stripped>,
        reference: &'a GitReference,
        #[serde(skip_serializing_if = "Option::is_none")]
        commit: Option<GitOid>,
        #[serde(skip_serializing_if = "Option::is_none")]
        subdirectory: Option<PortablePathBuf>,
        #[serde(skip_serializing_if = "Option::is_none")]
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

impl<'a> SourceReport<'a> {
    fn git(git: &'a GitUrl, subdirectory: Option<&Path>, path: Option<&Path>) -> Self {
        Self::Git {
            url: report_url(git.url()),
            reference: git.reference(),
            commit: git.resolved_commit(),
            subdirectory: subdirectory.map(PortablePathBuf::from),
            path: path.map(PortablePathBuf::from),
            lfs: git.lfs().enabled(),
        }
    }
}

/// Strip query and fragment values that may carry credentials in addition to sensitive userinfo.
fn report_url(url: &SafeUrl) -> SafeUrl<Stripped> {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    url.with_policy(Stripped)
}
