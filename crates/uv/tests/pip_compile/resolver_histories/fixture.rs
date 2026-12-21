use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::Deserialize;

use uv_normalize::PackageName;
use uv_pep440::VersionSpecifiers;
use uv_pep508::Requirement;
use uv_pypi_types::Yanked;
use uv_test::packse::PackseServer;
use uv_test::packse::scenario::{ArtifactMetadata, Package, PackageMetadata, WheelTag};

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Releases {
    versions: String,
    requires_python: Option<VersionSpecifiers>,
    #[serde(default)]
    requires: Vec<Requirement>,
    #[serde(default)]
    wheel_tags: Vec<WheelTag>,
    #[serde(default)]
    yanked: Yanked,
}

/// Serve each listed version with the wheel tags and metadata of its group.
pub(super) fn server(fixture: &str) -> Result<PackseServer> {
    Ok(PackseServer::from_packages(&packages(fixture)?))
}

pub(super) fn packages(fixture: &str) -> Result<BTreeMap<PackageName, Package>> {
    let histories: BTreeMap<PackageName, Vec<Releases>> = toml::from_str(fixture)?;
    let mut packages = BTreeMap::new();
    for (name, groups) in histories {
        let mut versions = BTreeMap::new();
        for group in groups {
            for version in group.versions.split_whitespace() {
                let metadata = PackageMetadata {
                    requires_python: group.requires_python.clone(),
                    requires: group.requires.clone(),
                    yanked: group.yanked.clone(),
                    wheel_tags: group.wheel_tags.clone(),
                    wheel: Some(ArtifactMetadata::default()),
                    ..PackageMetadata::default()
                };
                let previous = versions.insert(version.parse()?, metadata);
                ensure!(previous.is_none(), "duplicate release {name}=={version}");
            }
        }
        packages.insert(name, Package { versions });
    }
    Ok(packages)
}
