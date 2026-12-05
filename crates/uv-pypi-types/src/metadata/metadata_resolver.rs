//! Derived from `pypi_types_crate`.

use std::str::FromStr;

use itertools::Itertools;
use tracing::warn;

use uv_normalize::{ExtraName, PackageName};
use uv_pep440::{Version, VersionSpecifiers};
use uv_pep508::Requirement;

use crate::lenient_requirement::LenientRequirement;
use crate::metadata::Headers;
use crate::metadata::pyproject_toml::PyProjectToml;
use crate::{LenientVersionSpecifiers, MetadataError, VerbatimParsedUrl, metadata};

/// A subset of the full core metadata specification, including only the
/// fields that are relevant to dependency resolution.
///
/// Core Metadata 2.3 is specified in <https://packaging.python.org/specifications/core-metadata/>.
#[derive(Debug, Clone, rkyv::Archive, rkyv::Deserialize, rkyv::Serialize)]
#[rkyv(derive(Debug))]
pub struct ResolutionMetadata {
    // Mandatory fields
    pub name: PackageName,
    pub version: Version,
    // Optional fields
    #[rkyv(with = cache::CachedRequirements)]
    pub requires_dist: Box<[Requirement<VerbatimParsedUrl>]>,
    pub requires_python: Option<VersionSpecifiers>,
    pub provides_extra: Box<[ExtraName]>,
    /// Whether the version field is dynamic.
    pub dynamic: bool,
}

/// From <https://github.com/PyO3/python-pkginfo-rs/blob/d719988323a0cfea86d4737116d7917f30e819e2/src/metadata.rs#LL78C2-L91C26>
impl ResolutionMetadata {
    /// Parse the [`ResolutionMetadata`] from a `METADATA` file, as included in a built distribution (wheel).
    pub fn parse_metadata(content: &[u8]) -> Result<Self, MetadataError> {
        let headers = Headers::parse(content);

        let name = PackageName::from_owned(
            headers
                .get_first_value("Name")?
                .ok_or(MetadataError::FieldNotFound("Name"))?,
        )?;
        let version = Version::from_str(
            &headers
                .get_first_value("Version")?
                .ok_or(MetadataError::FieldNotFound("Version"))?,
        )
        .map_err(MetadataError::Pep440VersionError)?;
        let requires_dist = headers
            .get_all_values("Requires-Dist")?
            .map(|requires_dist| LenientRequirement::from_str(&requires_dist))
            .map_ok(Requirement::from)
            .collect::<Result<Box<_>, _>>()?;
        let requires_python = headers
            .get_first_value("Requires-Python")?
            .map(|requires_python| LenientVersionSpecifiers::from_str(&requires_python))
            .transpose()?
            .map(VersionSpecifiers::from);
        let provides_extra = headers
            .get_all_values("Provides-Extra")?
            .filter_map(|provides_extra| {
                if let Ok(extra_name) = ExtraName::from_owned(provides_extra) {
                    Some(extra_name)
                } else {
                    warn!("Ignoring invalid extra in metadata for `{name}`");
                    None
                }
            })
            .collect::<Box<_>>();
        let dynamic = headers
            .get_all_values("Dynamic")?
            .any(|field| field == "Version");

        Ok(Self {
            name,
            version,
            requires_dist,
            requires_python,
            provides_extra,
            dynamic,
        })
    }

    /// Read the [`ResolutionMetadata`] from a source distribution's `PKG-INFO` file, if it uses Metadata 2.2
    /// or later _and_ none of the required fields (`Requires-Python`, `Requires-Dist`, and
    /// `Provides-Extra`) are marked as dynamic.
    pub fn parse_pkg_info(content: &[u8]) -> Result<Self, MetadataError> {
        let headers = Headers::parse(content);

        // To rely on a source distribution's `PKG-INFO` file, the `Metadata-Version` field must be
        // present and set to a value of at least `2.2`.
        let metadata_version = headers
            .get_first_value("Metadata-Version")?
            .ok_or(MetadataError::FieldNotFound("Metadata-Version"))?;

        // Parse the version into (major, minor).
        let (major, minor) = metadata::parse_version(&metadata_version)?;
        if (major, minor) < (2, 2) || (major, minor) >= (3, 0) {
            return Err(MetadataError::UnsupportedMetadataVersion(metadata_version));
        }

        // If any of the fields we need are marked as dynamic, we can't use the `PKG-INFO` file.
        let mut dynamic = false;
        for field in headers.get_all_values("Dynamic")? {
            match field.as_str() {
                "Requires-Python" => return Err(MetadataError::DynamicField("Requires-Python")),
                "Requires-Dist" => return Err(MetadataError::DynamicField("Requires-Dist")),
                "Provides-Extra" => return Err(MetadataError::DynamicField("Provides-Extra")),
                "Version" => dynamic = true,
                _ => (),
            }
        }

        // The `Name` and `Version` fields are required, and can't be dynamic.
        let name = PackageName::from_owned(
            headers
                .get_first_value("Name")?
                .ok_or(MetadataError::FieldNotFound("Name"))?,
        )?;
        let version = Version::from_str(
            &headers
                .get_first_value("Version")?
                .ok_or(MetadataError::FieldNotFound("Version"))?,
        )
        .map_err(MetadataError::Pep440VersionError)?;

        // The remaining fields are required to be present.
        let requires_dist = headers
            .get_all_values("Requires-Dist")?
            .map(|requires_dist| LenientRequirement::from_str(&requires_dist))
            .map_ok(Requirement::from)
            .collect::<Result<Box<_>, _>>()?;
        let requires_python = headers
            .get_first_value("Requires-Python")?
            .map(|requires_python| LenientVersionSpecifiers::from_str(&requires_python))
            .transpose()?
            .map(VersionSpecifiers::from);
        let provides_extra = headers
            .get_all_values("Provides-Extra")?
            .filter_map(|provides_extra| {
                if let Ok(extra_name) = ExtraName::from_owned(provides_extra) {
                    Some(extra_name)
                } else {
                    warn!("Ignoring invalid extra in metadata for `{name}`");
                    None
                }
            })
            .collect::<Box<_>>();

        Ok(Self {
            name,
            version,
            requires_dist,
            requires_python,
            provides_extra,
            dynamic,
        })
    }

    /// Extract the metadata from a `pyproject.toml` file, as specified in PEP 621.
    ///
    /// If we're coming from a source distribution, we may already know the version (unlike for a
    /// source tree), so we can tolerate dynamic versions.
    pub fn parse_pyproject_toml(
        pyproject_toml: PyProjectToml,
        sdist_version: Option<&Version>,
    ) -> Result<Self, MetadataError> {
        let project = pyproject_toml
            .project
            .ok_or(MetadataError::FieldNotFound("project"))?;

        // If any of the fields we need were declared as dynamic, we can't use the `pyproject.toml` file.
        let mut dynamic = false;
        for field in project.dynamic.unwrap_or_default() {
            match field.as_str() {
                "dependencies" => return Err(MetadataError::DynamicField("dependencies")),
                "optional-dependencies" => {
                    return Err(MetadataError::DynamicField("optional-dependencies"));
                }
                "requires-python" => return Err(MetadataError::DynamicField("requires-python")),
                // When building from a source distribution, the version is known from the filename and
                // fixed by it, so we can pretend it's static.
                "version" => {
                    if sdist_version.is_none() {
                        return Err(MetadataError::DynamicField("version"));
                    }
                    dynamic = true;
                }
                _ => (),
            }
        }

        // If dependencies are declared with Poetry, and `project.dependencies` is omitted, treat
        // the dependencies as dynamic. The inclusion of a `project` table without defining
        // `project.dependencies` is almost certainly an error.
        if project.dependencies.is_none()
            && pyproject_toml.tool.and_then(|tool| tool.poetry).is_some()
        {
            return Err(MetadataError::PoetrySyntax);
        }

        let name = project.name;
        let version = project
            .version
            // When building from a source distribution, the version is known from the filename and
            // fixed by it, so we can pretend it's static.
            .or_else(|| sdist_version.cloned())
            .ok_or(MetadataError::FieldNotFound("version"))?;

        // Parse the Python version requirements.
        let requires_python = project
            .requires_python
            .map(|requires_python| {
                LenientVersionSpecifiers::from_str(&requires_python).map(VersionSpecifiers::from)
            })
            .transpose()?;

        // Extract the requirements.
        let requires_dist = project
            .dependencies
            .unwrap_or_default()
            .into_iter()
            .map(|requires_dist| LenientRequirement::from_str(&requires_dist))
            .map_ok(Requirement::from)
            .chain(
                project
                    .optional_dependencies
                    .as_ref()
                    .iter()
                    .flat_map(|index| {
                        index.iter().flat_map(|(extras, requirements)| {
                            requirements
                                .iter()
                                .map(|requires_dist| LenientRequirement::from_str(requires_dist))
                                .map_ok(Requirement::from)
                                .map_ok(move |requirement| {
                                    requirement.with_extra_marker(extras.clone())
                                })
                        })
                    }),
            )
            .collect::<Result<Box<_>, _>>()?;

        // Extract the optional dependencies.
        let provides_extra = project
            .optional_dependencies
            .unwrap_or_default()
            .into_keys()
            .collect::<Box<_>>();

        Ok(Self {
            name,
            version,
            requires_dist,
            requires_python,
            provides_extra,
            dynamic,
        })
    }
}

// Requirements in cached metadata use their resolved URLs. When resolution
// has turned a sensitive URL component into literal path text, store its
// diagnostic label as well.
mod cache {
    use super::{
        ExtraName, PackageName, Requirement, ResolutionMetadata, VerbatimParsedUrl, Version,
        VersionSpecifiers,
    };
    use serde::{Deserialize, Serialize};
    use std::borrow::Cow;
    use uv_pep508::{Pep508Error, Pep508ErrorSource, Pep508Url, VersionOrUrl};

    type Requirements = Box<[Requirement<VerbatimParsedUrl>]>;
    // The label and its index are captured together when the requirements are
    // serialized, and consumed before the deserialized list is exposed.
    type PathLabels = Vec<(usize, String)>;
    const UNKNOWN_FILE_LABEL: &str = "file:///***";

    // A list, even if empty, distinguishes a record with known local
    // declarations from one that stored only their resolved paths.
    fn path_labels(requirements: &[Requirement<VerbatimParsedUrl>]) -> Option<PathLabels> {
        let mut labels = None;
        for (index, requirement) in requirements.iter().enumerate() {
            let Some(VersionOrUrl::Url(url)) = &requirement.version_or_url else {
                continue;
            };
            if url.verbatim.scheme() != "file" {
                continue;
            }
            let labels = labels.get_or_insert_with(Vec::new);
            if let Some(label) = url.verbatim.cached_path_label() {
                labels.push((index, label));
            }
        }
        labels
    }

    #[derive(rkyv::Archive, rkyv::Serialize)]
    #[rkyv(remote = Requirements, derive(Debug))]
    pub struct CachedRequirements {
        #[rkyv(getter = std::convert::identity)]
        requirements: Requirements,
        #[rkyv(getter = path_labels)]
        labels: Option<PathLabels>,
    }

    impl From<CachedRequirements> for Requirements {
        fn from(mut cached: CachedRequirements) -> Self {
            let Some(labels) = cached.labels else {
                // A legacy cache record has only the resolved file URL. Any
                // part of its path could have originated in a sensitive field.
                for requirement in &mut cached.requirements {
                    if let Some(VersionOrUrl::Url(url)) = &mut requirement.version_or_url {
                        url.verbatim.restore_path_label(UNKNOWN_FILE_LABEL);
                    }
                }
                return cached.requirements;
            };
            for (index, label) in labels {
                if let Some(requirement) = cached.requirements.get_mut(index)
                    && let Some(VersionOrUrl::Url(url)) = &mut requirement.version_or_url
                {
                    url.verbatim.restore_path_label(&label);
                }
            }
            cached.requirements
        }
    }

    // A cached directory may disappear before the next read. A resolved filename that looks
    // like an unsupported archive can then surface in both the error and its source excerpt.
    fn parse_requirements<'a>(
        requirements: impl Iterator<Item = &'a str>,
        labels: Option<PathLabels>,
    ) -> Result<Requirements, Pep508Error<VerbatimParsedUrl>> {
        let requirements = requirements
            .enumerate()
            .map(|(index, input)| input.parse().map_err(|error| (index, error)))
            .collect::<Result<Requirements, _>>()
            .map_err(|(index, mut error)| {
                let label = match &labels {
                    None => Some(UNKNOWN_FILE_LABEL),
                    Some(labels) => labels
                        .iter()
                        .find_map(|(i, label)| (*i == index).then_some(label.as_str())),
                };
                if let Some(label) = label
                    && error.input[error.start..].starts_with("file:")
                    && let Pep508ErrorSource::UrlError(source) = error.message
                {
                    let masked =
                        VerbatimParsedUrl::with_redacted_url(*source, label.to_owned(), true);
                    error.message = Pep508ErrorSource::UrlError(Box::new(masked));
                    error
                        .input
                        .replace_range(error.start..error.start + error.len, label);
                    error.len = label.len();
                }
                error
            })?;
        Ok(CachedRequirements {
            requirements,
            labels,
        }
        .into())
    }

    impl<D> rkyv::with::DeserializeWith<ArchivedCachedRequirements, Requirements, D>
        for CachedRequirements
    where
        D: rkyv::rancor::Fallible + ?Sized,
        D::Error: rkyv::rancor::Source,
    {
        fn deserialize_with(
            field: &ArchivedCachedRequirements,
            deserializer: &mut D,
        ) -> Result<Requirements, D::Error> {
            let labels = rkyv::Deserialize::deserialize(&field.labels, deserializer)?;
            parse_requirements(
                field
                    .requirements
                    .iter()
                    .map(rkyv::string::ArchivedString::as_str),
                labels,
            )
            .map_err(rkyv::rancor::Source::new)
        }
    }

    #[derive(Deserialize)]
    #[serde(transparent)]
    struct CachedRequirement<'a>(#[serde(borrow)] Cow<'a, str>);

    #[derive(Serialize, Deserialize)]
    #[serde(rename = "ResolutionMetadata", rename_all = "kebab-case")]
    struct MetadataFields<'a, R> {
        name: Cow<'a, PackageName>,
        version: Cow<'a, Version>,
        requires_dist: R,
        requires_python: Option<Cow<'a, VersionSpecifiers>>,
        #[serde(alias = "provides-extras")]
        provides_extra: Cow<'a, [ExtraName]>,
        #[serde(default)]
        dynamic: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_labels: Option<PathLabels>,
    }

    impl<'de> Deserialize<'de> for ResolutionMetadata {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let human_readable = deserializer.is_human_readable();
            let mut fields: MetadataFields<'_, Vec<CachedRequirement<'_>>> =
                MetadataFields::deserialize(deserializer)?;
            if human_readable && fields.path_labels.is_none() {
                fields.path_labels = Some(Vec::new());
            }
            Ok(Self {
                name: fields.name.into_owned(),
                version: fields.version.into_owned(),
                requires_dist: parse_requirements(
                    fields.requires_dist.iter().map(|r| r.0.as_ref()),
                    fields.path_labels,
                )
                .map_err(serde::de::Error::custom)?,
                requires_python: fields.requires_python.map(Cow::into_owned),
                provides_extra: fields.provides_extra.into_owned().into_boxed_slice(),
                dynamic: fields.dynamic,
            })
        }
    }

    impl Serialize for ResolutionMetadata {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            // A MessagePack sequence is positional. Write named fields when
            // extending the record so older readers can skip the labels.
            #[derive(Serialize)]
            struct Named<'a> {
                #[serde(flatten)]
                fields: MetadataFields<'a, &'a [Requirement<VerbatimParsedUrl>]>,
            }

            let fields = MetadataFields {
                name: Cow::Borrowed(&self.name),
                version: Cow::Borrowed(&self.version),
                requires_dist: self.requires_dist.as_ref(),
                requires_python: self.requires_python.as_ref().map(Cow::Borrowed),
                provides_extra: Cow::Borrowed(&self.provides_extra),
                dynamic: self.dynamic,
                path_labels: path_labels(&self.requires_dist),
            };
            if fields.path_labels.is_none() {
                return fields.serialize(serializer);
            }

            Named { fields }.serialize(serializer)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::str::FromStr;

    use indoc::indoc;

    use uv_normalize::PackageName;
    use uv_pep440::Version;

    use super::*;
    use crate::MetadataError;

    fn legacy_record(path: &str) -> Result<Vec<u8>, rmp_serde::encode::Error> {
        rmp_serde::to_vec(&(
            "parent",
            "1",
            [path],
            None::<&str>,
            Vec::<&str>::new(),
            false,
        ))
    }

    /// A directory with a dotted query looks like an unsupported archive after it disappears.
    #[cfg(unix)]
    #[test]
    fn removed_cached_directory() -> anyhow::Result<()> {
        let directory = tempfile::Builder::new()
            .suffix("?flavor=one.two")
            .tempdir()?;
        let url = uv_redacted::SafeUrl::from_file_path(directory.path()).unwrap();
        let literal = format!("demo @ {url}");
        let prefix = url.as_str().strip_suffix("%3Fflavor=one.two").unwrap();
        let declaration = format!("demo @ {prefix}?flavor=one.two");
        let mut metadata = ResolutionMetadata::parse_metadata(
            format!(
                "Metadata-Version: 2.3\nName: parent\nVersion: 1\nRequires-Dist: other\nRequires-Dist: {declaration}\n"
            )
            .as_bytes(),
        )?;
        let cached = rmp_serde::to_vec(&metadata)?;
        let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&metadata)?;
        metadata.requires_dist[1] = literal.parse()?;
        let ordinary = rmp_serde::to_vec(&metadata)?;
        let legacy = legacy_record(&literal)?;
        directory.close()?;

        let error = |bytes: &[u8]| {
            rmp_serde::from_slice::<ResolutionMetadata>(bytes)
                .unwrap_err()
                .to_string()
        };
        let message = error(&cached);
        // Replace only the temporary directory and its part of the underline.
        let location = "file:///demo";
        let displayed = message.replace(prefix, location).replacen(
            &"^".repeat(prefix.len()),
            &"^".repeat(location.len()),
            1,
        );
        insta::assert_snapshot!(displayed, @"
        Expected path (`file:///demo`) to end in a supported file extension: `.whl`, `.tar.gz`, `.zip`, `.tar.bz2`, `.tar.lz`, `.tar.lzma`, `.tar.xz`, `.tar.zst`, `.tar`, `.tbz`, `.tgz`, `.tlz`, or `.txz`
        demo @ file:///demo
               ^^^^^^^^^^^^
        ");
        let archived = rkyv::from_bytes::<ResolutionMetadata, rkyv::rancor::BoxedError>(&archived)
            .unwrap_err();
        assert_eq!(archived.to_string(), message);
        assert!(error(&ordinary).contains(&literal));
        insta::assert_snapshot!(error(&legacy), @"
        Expected path (`file:///***`) to end in a supported file extension: `.whl`, `.tar.gz`, `.zip`, `.tar.bz2`, `.tar.lz`, `.tar.lzma`, `.tar.xz`, `.tar.zst`, `.tar`, `.tbz`, `.tgz`, `.tlz`, or `.txz`
        demo @ file:///***
               ^^^^^^^^^^^
        ");
        Ok(())
    }

    /// The same cached filename can come from a query or a literal path.
    #[test]
    fn legacy_file_requirement() -> anyhow::Result<()> {
        let path = "demo @ file:///C:/tmp/demo%3Fflavor=1";
        let record = legacy_record(path)?;
        let cached: ResolutionMetadata = rmp_serde::from_slice(&record)?;
        let requirement = &cached.requires_dist[0];
        assert_eq!(requirement.to_string(), "demo @ file:///***");
        assert_eq!(requirement.display_for_serialization().to_string(), path);

        // A current record explicitly identifies the filename as literal.
        let mut literal = cached;
        literal.requires_dist[0] = path.parse()?;
        let record = rmp_serde::to_vec(&literal)?;
        let cached: ResolutionMetadata = rmp_serde::from_slice(&record)?;
        assert_eq!(cached.requires_dist[0].to_string(), path);
        Ok(())
    }

    /// Preserve both the diagnostic spelling and the report location of a cached file.
    #[test]
    fn cached_local_requirement_with_query() -> anyhow::Result<()> {
        use uv_pep508::VersionOrUrl;

        let metadata = ResolutionMetadata::parse_metadata(
            indoc! {"
                Metadata-Version: 2.3
                Name: parent
                Version: 1
                Requires-Dist: demo @ file:///C:/tmp/demo?flavor=1
                Requires-Dist: nested @ file:///C:/tmp/file://private@example.org/leaf
            "}
            .as_bytes(),
        )?;
        let encoded = rmp_serde::to_vec(&metadata)?;
        let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&metadata)?;
        let decoded: ResolutionMetadata = rmp_serde::from_slice(&encoded)?;
        let restored = rkyv::from_bytes::<ResolutionMetadata, rkyv::rancor::Error>(&archived)?;
        for cached in [&metadata, &decoded, &restored] {
            assert_eq!(cached.requires_dist, metadata.requires_dist);
            assert_eq!(
                cached.requires_dist[0].to_string(),
                "demo @ file:///C:/tmp/demo"
            );
            let Some(VersionOrUrl::Url(nested)) = &cached.requires_dist[1].version_or_url else {
                unreachable!("expected a URL requirement");
            };
            assert_eq!(
                nested.verbatim.to_string(),
                "file:///C:/tmp/file://*******@example.org/leaf"
            );
            assert_eq!(
                nested.verbatim.file_url_for_report().unwrap().to_string(),
                "file:///***"
            );
        }
        Ok(())
    }

    /// The cache stores the resolved URL separately from its masked declaration.
    #[test]
    fn cached_local_requirement_protects_nested_labels() -> anyhow::Result<()> {
        use uv_pep508::{VerbatimUrl, VersionOrUrl};

        let metadata = ResolutionMetadata::parse_metadata(
            indoc! {"
                Metadata-Version: 2.3
                Name: top
                Version: 1
                Requires-Dist: parent @ file:///C:/tmp/file://private@example.org/parent
            "}
            .as_bytes(),
        )?;
        let encoded = rmp_serde::to_vec(&metadata)?;
        let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&metadata)?;
        let child = "file:///C:/tmp/file:/private@example.org/parent/leaf#tag";
        for metadata in [
            metadata,
            rmp_serde::from_slice(&encoded)?,
            rkyv::from_bytes::<ResolutionMetadata, rkyv::rancor::Error>(&archived)?,
        ] {
            let Some(VersionOrUrl::Url(parent)) = &metadata.requires_dist[0].version_or_url else {
                unreachable!("expected a URL requirement");
            };
            let mut url = VerbatimUrl::parse_url(child)?.with_given(child);
            url.inherit_directory_origin(&parent.verbatim.directory_origin().unwrap());
            assert_eq!(
                url.redacted_source_url().unwrap(),
                "file:///C:/tmp/file:/*******************/parent/leaf#***"
            );
        }
        Ok(())
    }

    #[test]
    fn test_parse_metadata() {
        let s = "Metadata-Version: 1.0";
        let meta = ResolutionMetadata::parse_metadata(s.as_bytes());
        assert_matches!(meta, Err(MetadataError::FieldNotFound("Name")));

        let s = indoc! {"
            Metadata-Version: 1.0
            Name: asdf
        "};
        let meta = ResolutionMetadata::parse_metadata(s.as_bytes());
        assert_matches!(meta, Err(MetadataError::FieldNotFound("Version")));

        let s = indoc! {"
            Metadata-Version: 1.0
            Name: asdf
            Version: 1.0"
        };
        let meta = ResolutionMetadata::parse_metadata(s.as_bytes()).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));

        let s = indoc! {"
            Metadata-Version: 1.0
            Name: asdf
            Version: 1.0
            Author: 中文

            一个 Python 包
        "};
        let meta = ResolutionMetadata::parse_metadata(s.as_bytes()).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));

        let s = indoc! {"
            Metadata-Version: 1.0
            Name: =?utf-8?q?foobar?=
            Version: 1.0
        "};
        let meta = ResolutionMetadata::parse_metadata(s.as_bytes()).unwrap();
        assert_eq!(meta.name, PackageName::from_str("foobar").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));

        let s = indoc! {"
            Metadata-Version: 1.0
            Name: =?utf-8?q?=C3=A4_space?= <x@y.org>
            Version: 1.0
        "};
        let meta = ResolutionMetadata::parse_metadata(s.as_bytes());
        assert_matches!(meta, Err(MetadataError::InvalidName(_)));
    }

    #[test]
    fn test_parse_pkg_info() {
        let s = "Metadata-Version: 2.1";
        let meta = ResolutionMetadata::parse_pkg_info(s.as_bytes());
        assert_matches!(meta, Err(MetadataError::UnsupportedMetadataVersion(_)));

        let s = indoc! {"
            Metadata-Version: 2.2
            Name: asdf
        "};
        let meta = ResolutionMetadata::parse_pkg_info(s.as_bytes());
        assert_matches!(meta, Err(MetadataError::FieldNotFound("Version")));

        let s = indoc! {"
            Metadata-Version: 2.3
            Name: asdf
        "};
        let meta = ResolutionMetadata::parse_pkg_info(s.as_bytes());
        assert_matches!(meta, Err(MetadataError::FieldNotFound("Version")));

        let s = indoc! {"
            Metadata-Version: 2.3
            Name: asdf
            Version: 1.0
        "};
        let meta = ResolutionMetadata::parse_pkg_info(s.as_bytes()).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));

        let s = indoc! {"
            Metadata-Version: 2.3
            Name: asdf
            Version: 1.0
            Dynamic: Requires-Dist
        "};
        let meta = ResolutionMetadata::parse_pkg_info(s.as_bytes()).unwrap_err();
        assert_matches!(meta, MetadataError::DynamicField("Requires-Dist"));

        let s = indoc! {"
            Metadata-Version: 2.3
            Name: asdf
            Version: 1.0
            Requires-Dist: foo"
        };
        let meta = ResolutionMetadata::parse_pkg_info(s.as_bytes()).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));
        assert_eq!(*meta.requires_dist, ["foo".parse().unwrap()]);
    }

    #[test]
    fn test_parse_pyproject_toml() {
        let s = r#"
        [project]
        name = "asdf"
    "#;
        let pyproject = PyProjectToml::from_toml(s, "pyproject.toml").unwrap();
        let meta = ResolutionMetadata::parse_pyproject_toml(pyproject, None);
        assert_matches!(meta, Err(MetadataError::FieldNotFound("version")));

        let s = r#"
        [project]
        name = "asdf"
        dynamic = ["version"]
    "#;
        let pyproject = PyProjectToml::from_toml(s, "pyproject.toml").unwrap();
        let meta = ResolutionMetadata::parse_pyproject_toml(pyproject, None);
        assert_matches!(meta, Err(MetadataError::DynamicField("version")));

        let s = r#"
        [project]
        name = "asdf"
        version = "1.0"
    "#;
        let pyproject = PyProjectToml::from_toml(s, "pyproject.toml").unwrap();
        let meta = ResolutionMetadata::parse_pyproject_toml(pyproject, None).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));
        assert!(meta.requires_python.is_none());
        assert!(meta.requires_dist.is_empty());
        assert!(meta.provides_extra.is_empty());

        let s = r#"
        [project]
        name = "asdf"
        version = "1.0"
        requires-python = ">=3.6"
    "#;
        let pyproject = PyProjectToml::from_toml(s, "pyproject.toml").unwrap();
        let meta = ResolutionMetadata::parse_pyproject_toml(pyproject, None).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));
        assert_eq!(meta.requires_python, Some(">=3.6".parse().unwrap()));
        assert!(meta.requires_dist.is_empty());
        assert!(meta.provides_extra.is_empty());

        let s = r#"
        [project]
        name = "asdf"
        version = "1.0"
        requires-python = ">=3.6"
        dependencies = ["foo"]
    "#;
        let pyproject = PyProjectToml::from_toml(s, "pyproject.toml").unwrap();
        let meta = ResolutionMetadata::parse_pyproject_toml(pyproject, None).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));
        assert_eq!(meta.requires_python, Some(">=3.6".parse().unwrap()));
        assert_eq!(*meta.requires_dist, ["foo".parse().unwrap()]);
        assert!(meta.provides_extra.is_empty());

        let s = r#"
        [project]
        name = "asdf"
        version = "1.0"
        requires-python = ">=3.6"
        dependencies = ["foo"]

        [project.optional-dependencies]
        dotenv = ["bar"]
    "#;
        let pyproject = PyProjectToml::from_toml(s, "pyproject.toml").unwrap();
        let meta = ResolutionMetadata::parse_pyproject_toml(pyproject, None).unwrap();
        assert_eq!(meta.name, PackageName::from_str("asdf").unwrap());
        assert_eq!(meta.version, Version::new([1, 0]));
        assert_eq!(meta.requires_python, Some(">=3.6".parse().unwrap()));
        assert_eq!(
            *meta.requires_dist,
            [
                "foo".parse().unwrap(),
                "bar; extra == \"dotenv\"".parse().unwrap()
            ]
        );
        assert_eq!(*meta.provides_extra, ["dotenv".parse().unwrap()]);
    }
}
