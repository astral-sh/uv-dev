use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use regex::{Regex, regex};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;
use uv_git_types::{GitReference, GitUrl};
use uv_redacted::policy::Stripped;
use uv_redacted::{SafeUrl, SafeUrlError};

use crate::{HashAlgorithm, Hashes};

/// Metadata for a distribution that was installed via a direct URL.
///
/// See: <https://packaging.python.org/en/latest/specifications/direct-url-data-structure/>
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case", untagged)]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
pub enum DirectUrl {
    /// The direct URL is a local directory. For example:
    /// ```json
    /// {"url": "file:///home/user/project", "dir_info": {}}
    /// ```
    LocalDirectory {
        #[cfg_attr(feature = "schemars", schemars(with = "String", extend("pattern" = "^file://[^/]*/")))]
        url: SafeUrl<Stripped>,
        dir_info: DirInfo,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schemars", schemars(with = "String", extend("not" = serde_json::json!({"pattern": invalid_subdirectory().as_str()}))))]
        subdirectory: Option<Box<Path>>,
    },
    /// The direct URL is a path to an archive. For example:
    /// ```json
    /// {"archive_info": {"hash": "sha256=75909db2664838d015e3d9139004ee16711748a52c8f336b52882266540215d8", "hashes": {"sha256": "75909db2664838d015e3d9139004ee16711748a52c8f336b52882266540215d8"}}, "url": "https://files.pythonhosted.org/packages/b8/8b/31273bf66016be6ad22bb7345c37ff350276cfd46e389a0c2ac5da9d9073/wheel-0.41.2-py3-none-any.whl"}
    /// ```
    ArchiveUrl {
        /// The archive URL without a subdirectory fragment.
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: SafeUrl<Stripped>,
        archive_info: ArchiveInfo,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schemars", schemars(with = "String", extend("not" = serde_json::json!({"pattern": invalid_subdirectory().as_str()}))))]
        subdirectory: Option<Box<Path>>,
    },
    /// The direct URL is path to a VCS repository. For example:
    /// ```json
    /// {"url": "https://github.com/pallets/flask.git", "vcs_info": {"commit_id": "8d9519df093864ff90ca446d4af2dc8facd3c542", "vcs": "git", "git_lfs": true }}
    /// ```
    VcsUrl {
        #[serde(flatten)]
        url: VcsUrl,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "schemars", schemars(with = "String", extend("not" = serde_json::json!({"pattern": invalid_subdirectory().as_str()}))))]
        subdirectory: Option<Box<Path>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
}

impl DirectUrl {
    /// Prepare an installed origin record for inspection.
    pub fn for_report(&self) -> Option<Self> {
        let subdirectory = match self {
            Self::LocalDirectory {
                url, subdirectory, ..
            } => {
                if url.scheme() != "file" || !url.path().starts_with('/') {
                    return None;
                }
                subdirectory
            }
            Self::VcsUrl {
                url, subdirectory, ..
            } => {
                let revision = url.vcs_info.commit_id.as_deref()?;
                if !url.vcs_info.vcs.valid_commit_id(revision) {
                    return None;
                }
                // The VCS prefix changes URL parsing. Require the underlying repository URL
                // to recognize the same authority before relying on userinfo removal.
                let transport = SafeUrl::parse(url.transport()).ok()?;
                if transport.scheme() == "file" {
                    if !url.url.path().starts_with('/') {
                        return None;
                    }
                } else if transport.host().is_none() || url.url.host().is_none() {
                    return None;
                }
                subdirectory
            }
            Self::ArchiveUrl {
                archive_info,
                subdirectory,
                ..
            } => {
                if !archive_info.valid_hashes() {
                    return None;
                }
                subdirectory
            }
        };
        if let Some(path) = subdirectory
            && invalid_subdirectory().is_match(path.to_str()?)
        {
            return None;
        }
        Some(self.clone().sanitized())
    }

    pub(crate) fn sanitized(mut self) -> Self {
        let url = match &mut self {
            Self::LocalDirectory { url, .. } | Self::ArchiveUrl { url, .. } => url,
            Self::VcsUrl { url, .. } => &mut url.url,
        };
        *url = url.to_report_url().into_url().with_policy(Stripped);
        self
    }
}

/// The repository URL and VCS information for a `direct_url.json` source.
///
/// The URL's VCS prefix matches the kind in [`VcsInfo`], for example `git+https://...`.
/// Serialized metadata omits the prefix and sensitive userinfo, while retaining the complete query.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VcsUrl {
    #[cfg_attr(feature = "schemars", schemars(with = "String", extend("pattern" = "^(file:/|[a-zA-Z][a-zA-Z0-9+.-]*://[^/?#])")))]
    url: SafeUrl<Stripped>,
    vcs_info: VcsInfo,
}

impl VcsUrl {
    /// Parse a transport URL from `direct_url.json` with its VCS information.
    ///
    /// The VCS kind is added as a prefix before parsing, for example `https://...` becomes
    /// `git+https://...` for Git.
    ///
    /// # Errors
    ///
    /// Returns an error if the prefixed URL is invalid or has ambiguous credentials.
    fn parse(url: &str, vcs_info: VcsInfo) -> Result<Self, SafeUrlError> {
        Ok(Self {
            url: SafeUrl::parse(&format!("{}+{url}", vcs_info.vcs))?.with_policy(Stripped),
            vcs_info,
        })
    }

    fn transport(&self) -> &str {
        &self.url.as_str()[self.vcs_info.vcs.as_str().len() + 1..]
    }

    /// Return the repository URL with its VCS prefix.
    pub fn url(&self) -> &SafeUrl<Stripped> {
        &self.url
    }

    /// Return the VCS metadata, including its kind and any revision.
    pub fn vcs_info(&self) -> &VcsInfo {
        &self.vcs_info
    }
}

impl From<&GitUrl> for VcsUrl {
    /// Build the metadata URL from the repository URL with a `git+` prefix; revisions and derived
    /// metadata are stored separately.
    fn from(value: &GitUrl) -> Self {
        // A `GitUrl` may contain a repository URL accepted without the ambiguous-credential check.
        // Reapplying the check when adding `git+` would reject those URLs.
        let url = SafeUrl::parse_relaxed(&format!("git+{}", value.url().as_str()))
            .expect("Git URL is invalid")
            .with_policy(Stripped);
        Self {
            url,
            vcs_info: VcsInfo {
                vcs: VcsKind::Git,
                commit_id: value.precise().as_ref().map(ToString::to_string),
                requested_revision: value.reference().as_str().map(ToString::to_string),
                git_lfs: value.lfs().enabled().then_some(true),
            },
        }
    }
}

impl Serialize for VcsUrl {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // Strip credentials before removing the VCS prefix to retain the passwordless
        // `git` username for `git+https` URLs.
        let url = self.url.without_credentials();
        let mut state = serializer.serialize_struct("VcsUrl", 2)?;
        state.serialize_field("url", &url.as_str()[self.vcs_info.vcs.as_str().len() + 1..])?;
        state.serialize_field("vcs_info", &self.vcs_info)?;
        state.end()
    }
}

/// A failure to read the metadata schema or parse its URL.
#[derive(Debug, Error)]
pub enum DirectUrlError {
    /// The JSON cannot be read or does not match the direct URL metadata schema.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The metadata matches the schema, but URL parsing failed.
    #[error(transparent)]
    Url(#[from] SafeUrlError),
}

/// Read `direct_url.json` and return its decoded [`DirectUrl`] and reconstructed [`SafeUrl`].
///
/// The URL can include a VCS prefix and revision, an archive hash, or a subdirectory fragment
/// derived from the metadata.
///
/// # Errors
///
/// Returns [`DirectUrlError::Json`] if reading fails, the JSON is malformed, or the metadata does
/// not match the expected schema. Returns [`DirectUrlError::Url`] if the metadata matches the
/// schema but its URL cannot be parsed.
///
/// Installed metadata from other tools may contain URLs that cannot be parsed, such as SCP-style
/// Git addresses. Distinguishing URL errors lets callers ignore an unusable origin without
/// ignoring malformed metadata or read errors.
pub fn read_direct_url_json(reader: impl Read) -> Result<(DirectUrl, SafeUrl), DirectUrlError> {
    let metadata: unparsed::DirectUrl = serde_json::from_reader(reader)?;
    let metadata = match metadata {
        unparsed::DirectUrl::LocalDirectory {
            url,
            dir_info,
            subdirectory,
        } => DirectUrl::LocalDirectory {
            url: SafeUrl::parse(&url)?.with_policy(Stripped),
            dir_info,
            subdirectory,
        },
        unparsed::DirectUrl::ArchiveUrl {
            url,
            archive_info,
            subdirectory,
        } => DirectUrl::ArchiveUrl {
            url: SafeUrl::parse(&url)?.with_policy(Stripped),
            archive_info,
            subdirectory,
        },
        unparsed::DirectUrl::VcsUrl {
            url,
            vcs_info,
            subdirectory,
            path,
        } => DirectUrl::VcsUrl {
            url: VcsUrl::parse(&url, vcs_info)?,
            subdirectory,
            path,
        },
    };
    let url = SafeUrl::from(&metadata);
    Ok((metadata, url))
}

mod unparsed {
    use std::path::{Path, PathBuf};

    use serde::Deserialize;

    use super::{ArchiveInfo, DirInfo, VcsInfo};

    /// Direct URL metadata with an unparsed URL, so schema and URL errors can be handled separately.
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case", untagged)]
    pub(super) enum DirectUrl {
        LocalDirectory {
            url: String,
            dir_info: DirInfo,
            subdirectory: Option<Box<Path>>,
        },
        ArchiveUrl {
            url: String,
            archive_info: ArchiveInfo,
            subdirectory: Option<Box<Path>>,
        },
        VcsUrl {
            url: String,
            vcs_info: VcsInfo,
            subdirectory: Option<Box<Path>>,
            path: Option<PathBuf>,
        },
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DirInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editable: Option<bool>,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ArchiveInfo {
    /// Legacy `algorithm=digest` pair. If `hashes` is present it contains this digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schemars", schemars(with = "String", extend("pattern" = legacy_hash_pattern(), "not" = serde_json::json!({"pattern": "\n"}))))]
    pub(crate) hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schemars", schemars(with = "BTreeMap<String, String>", extend(
        "propertyNames" = hash_component_schema(hash_name()),
        "additionalProperties" = hash_component_schema(hex_digest())
    )))]
    pub(crate) hashes: Option<BTreeMap<String, String>>,
}

#[cfg(feature = "schemars")]
fn legacy_hash_pattern() -> String {
    format!(
        "{}={}",
        hash_name().as_str().trim_end_matches('$'),
        hex_digest().as_str().trim_start_matches('^')
    )
}

#[cfg(feature = "schemars")]
fn hash_component_schema(pattern: &Regex) -> serde_json::Value {
    // Python's `$` anchor also matches immediately before a trailing newline.
    serde_json::json!({"type": "string", "pattern": pattern.as_str(), "not": {"pattern": "\n"}})
}

impl ArchiveInfo {
    /// The legacy hash, if present alongside the dictionary, must describe the same digest.
    fn valid_hashes(&self) -> bool {
        let valid =
            |name: &str, digest: &str| hash_name().is_match(name) && hex_digest().is_match(digest);
        if let Some(hashes) = &self.hashes
            && !hashes.iter().all(|(name, digest)| valid(name, digest))
        {
            return false;
        }
        let Some(hash) = &self.hash else {
            return true;
        };
        let Some((name, digest)) = hash.split_once('=') else {
            return false;
        };
        valid(name, digest)
            && self.hashes.as_ref().is_none_or(|hashes| {
                hashes
                    .get(name)
                    .is_some_and(|value| value.eq_ignore_ascii_case(digest))
            })
    }
}

/// Hash names are extensible, including aliases accepted by Python's hashlib.
fn hash_name() -> &'static Regex {
    regex!(r"^[a-zA-Z0-9][a-zA-Z0-9._/-]*$")
}

fn hex_digest() -> &'static Regex {
    regex!(r"^(?:[a-fA-F0-9]{2})+$")
}

/// An origin's subdirectory is relative to its project, including across platforms.
fn invalid_subdirectory() -> &'static Regex {
    regex!(r"^(?:[/\\]|[a-zA-Z]:)|\u0000")
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schemars", schemars(extend("required" = ["vcs", "commit_id"], "oneOf" = VcsKind::revision_schemas())))]
pub struct VcsInfo {
    pub vcs: VcsKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schemars", schemars(with = "String", extend("minLength" = 1)))]
    pub commit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_lfs: Option<bool>, // Prefix lfs with VcsKind::Git per PEP 610
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VcsKind {
    Git,
    Hg,
    Bzr,
    Svn,
}

impl VcsKind {
    /// Constrain the installed commit ID according to the accompanying VCS tag.
    #[cfg(feature = "schemars")]
    fn revision_schemas() -> [serde_json::Value; 4] {
        [Self::Git, Self::Hg, Self::Bzr, Self::Svn].map(|kind| {
            let (lengths, invalid) = kind.commit_id_constraints();
            let mut revision =
                serde_json::json!({"type": "string", "not": {"pattern": invalid.as_str()}});
            if !lengths.is_empty() {
                revision["oneOf"] = lengths
                    .iter()
                    .map(|length| serde_json::json!({"minLength": length, "maxLength": length}))
                    .collect();
            }
            serde_json::json!({"properties": {"vcs": {"const": kind}, "commit_id": revision}})
        })
    }

    /// Validate the shape of the installed revision described by the
    /// [Direct URL specification](https://packaging.python.org/en/latest/specifications/direct-url-data-structure/#registered-vcs).
    fn valid_commit_id(self, id: &str) -> bool {
        let (lengths, invalid) = self.commit_id_constraints();
        !id.is_empty()
            && (lengths.is_empty() || lengths.contains(&id.len()))
            && !invalid.is_match(id)
    }

    fn commit_id_constraints(self) -> (&'static [usize], &'static Regex) {
        match self {
            // Git repositories can use SHA-1 or SHA-256 object names.
            Self::Git => (&[40, 64], regex!(r"[^a-fA-F0-9]")),
            Self::Hg => (&[40], regex!(r"[^a-fA-F0-9]")),
            Self::Svn => (&[], regex!(r"[^0-9]")),
            // Bazaar revision IDs are UTF-8 without whitespace. Spell out the characters
            // because regular expression engines disagree about whitespace, e.g., U+FEFF.
            Self::Bzr => (
                &[],
                regex!(
                    r"[\u0000-\u0020\u007f-\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]"
                ),
            ),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Hg => "hg",
            Self::Bzr => "bzr",
            Self::Svn => "svn",
        }
    }
}

impl std::fmt::Display for VcsKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<&DirectUrl> for SafeUrl {
    fn from(value: &DirectUrl) -> Self {
        match value {
            DirectUrl::LocalDirectory {
                url,
                subdirectory,
                dir_info: _,
            } => {
                let mut url = url.as_url().clone();
                if let Some(subdirectory) = subdirectory {
                    url.set_fragment(Some(&format!("subdirectory={}", subdirectory.display())));
                }
                url
            }
            DirectUrl::ArchiveUrl {
                url,
                subdirectory,
                archive_info,
            } => {
                let mut url = url.as_url().clone();
                let mut fragments = Vec::new();
                if let Some(subdirectory) = subdirectory {
                    fragments.push(format!("subdirectory={}", subdirectory.display()));
                }
                if let Some(hash) = archive_info
                    .hashes
                    .as_ref()
                    .and_then(|hashes| {
                        HashAlgorithm::preferred().find_map(|algorithm| {
                            hashes
                                .get(algorithm.as_str())
                                .map(|digest| format!("{algorithm}={digest}"))
                        })
                    })
                    .or_else(|| {
                        let hash = archive_info.hash.as_ref()?;
                        Hashes::parse_fragment(hash).is_ok().then(|| hash.clone())
                    })
                {
                    fragments.push(hash);
                }
                if !fragments.is_empty() {
                    url.set_fragment(Some(&fragments.join("&")));
                }
                url
            }
            DirectUrl::VcsUrl {
                url,
                subdirectory,
                path,
            } => {
                let vcs_info = url.vcs_info();
                let mut url = url.url().as_url().clone();
                if let Some(commit_id) = &vcs_info.commit_id {
                    let path = format!("{}@{commit_id}", url.path());
                    url.set_path(&path);
                } else if let Some(requested_revision) = &vcs_info.requested_revision {
                    let requested_revision = match vcs_info.vcs {
                        VcsKind::Git => GitReference::encode_rev(requested_revision),
                        VcsKind::Hg | VcsKind::Bzr | VcsKind::Svn => {
                            requested_revision.as_str().into()
                        }
                    };
                    let path = format!("{}@{requested_revision}", url.path());
                    url.set_path(&path);
                }
                let mut frags: Vec<String> = Vec::new();
                if let Some(subdirectory) = subdirectory {
                    frags.push(format!("subdirectory={}", subdirectory.display()));
                }
                // Displays nicely that lfs was used
                if let Some(true) = vcs_info.git_lfs {
                    frags.push("lfs=true".to_string());
                }
                if let Some(path) = path {
                    frags.push(format!("path={}", path.display()));
                }
                if !frags.is_empty() {
                    url.set_fragment(Some(&frags.join("&")));
                }
                url
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use test_case::test_case;

    use super::{DirectUrl, VcsInfo, VcsKind, VcsUrl, read_direct_url_json};
    use uv_redacted::SafeUrl;

    #[test]
    fn archive_serialization_strips_userinfo_and_retains_query() -> Result<()> {
        let (metadata, _) = read_direct_url_json(
            br#"{"url":"https://user:password@example.com/project.whl?sig=signature&download=1","archive_info":{}}"#.as_slice(),
        )?;

        assert_eq!(SafeUrl::from(&metadata).password(), Some("password"));
        insta::assert_json_snapshot!(metadata, @r#"
        {
          "url": "https://example.com/project.whl?sig=signature&download=1",
          "archive_info": {}
        }
        "#);
        insta::assert_snapshot!(format!("{metadata:?}"), @r#"ArchiveUrl { url: SafeUrl { scheme: "https", cannot_be_a_base: false, username: "user", password: Some("****"), host: Some(Domain("example.com")), port: None, path: "/project.whl", query: Some("sig=****&download=1"), fragment: None }, archive_info: ArchiveInfo { hash: None, hashes: None }, subdirectory: None }"#);
        Ok(())
    }

    #[test]
    fn vcs_origin_without_a_commit_is_omitted_from_reports() -> Result<()> {
        let (metadata, _) = read_direct_url_json(
            br#"{"url":"https://example.com/project.git","vcs_info":{"vcs":"git","requested_revision":"main"}}"#.as_slice(),
        )?;
        assert!(metadata.for_report().is_none());
        Ok(())
    }

    #[test]
    fn directory_origin_requires_a_file_url() -> Result<()> {
        for (url, expected) in [
            ("file:///local/project", true),
            ("file://server/share/project", true),
            ("https://example.com/project", false),
        ] {
            let json = serde_json::json!({"url": url, "dir_info": {}});
            let (metadata, _) = read_direct_url_json(json.to_string().as_bytes())?;
            assert_eq!(metadata.for_report().is_some(), expected, "{url}");
        }
        Ok(())
    }

    #[test]
    fn archive_origin_requires_consistent_hashes() -> Result<()> {
        let digest = "ab".repeat(32);
        let hash = format!("sha256={digest}");
        let different = "cd".repeat(32);
        for (info, expected) in [
            (serde_json::json!({}), true),
            (serde_json::json!({"hash":hash}), true),
            (serde_json::json!({"hashes":{"sha3_256":digest}}), true),
            (
                serde_json::json!({"hash":hash, "hashes":{"sha256":digest.to_ascii_uppercase()}}),
                true,
            ),
            (serde_json::json!({"hash":"not-a-hash"}), false),
            (serde_json::json!({"hash":"=aa"}), false),
            (serde_json::json!({"hash":"sha256="}), false),
            (serde_json::json!({"hashes":{"":"aa"}}), false),
            (serde_json::json!({"hashes":{"sha256":"gg"}}), false),
            (serde_json::json!({"hashes":{"sha256":"abc"}}), false),
            (
                serde_json::json!({"hash":hash,"hashes":{"sha256":different}}),
                false,
            ),
            (
                serde_json::json!({"hash":hash,"hashes":{"sha3_256":digest}}),
                false,
            ),
        ] {
            let json = serde_json::json!({"url":"https://example.org/pkg.whl","archive_info":info});
            let (metadata, _) = read_direct_url_json(json.to_string().as_bytes())?;
            assert_eq!(metadata.for_report().is_some(), expected, "{info}");
        }
        Ok(())
    }

    #[test]
    fn origin_subdirectory_is_relative() -> Result<()> {
        for (subdirectory, expected) in [
            ("", true),
            (".", true),
            ("src/python", true),
            (r"src\python", true),
            ("/absolute", false),
            ("C:/absolute", false),
            (r"C:\absolute", false),
            (r"\rooted", false),
            (r"\\host\share\project", false),
            ("src\0pkg", false),
        ] {
            let json =
                serde_json::json!({"url":"file:///root","dir_info":{},"subdirectory":subdirectory});
            let (metadata, _) = read_direct_url_json(json.to_string().as_bytes())?;
            assert_eq!(metadata.for_report().is_some(), expected, "{subdirectory}");
        }
        Ok(())
    }

    #[test]
    fn vcs_origin_requires_a_revision_for_its_kind() -> Result<()> {
        let sha1 = "aA01".repeat(10);
        let sha256 = "aA01".repeat(16);
        for (kind, id, expected) in [
            ("git", sha1.as_str(), true),
            ("git", sha256.as_str(), true),
            ("git", "main", false),
            ("git", "deadbeef", false),
            ("git", &"x".repeat(40), false),
            ("hg", &sha1, true),
            ("hg", "1", false),
            ("hg", &sha256, false),
            ("svn", "42", true),
            ("svn", "r42", false),
            ("svn", "٤٢", false),
            ("bzr", "user@example.org-20260101-revision", true),
            ("bzr", "two words", false),
            ("bzr", "\u{feff}", false),
        ] {
            let json = serde_json::json!({
                "url": "https://example.org/repo",
                "vcs_info": {"vcs": kind, "commit_id": id},
            });
            let (metadata, _) = read_direct_url_json(json.to_string().as_bytes())?;
            assert_eq!(metadata.for_report().is_some(), expected, "{kind}: {id}");
        }
        Ok(())
    }

    #[test]
    fn vcs_origin_requires_a_repository_url() -> Result<()> {
        // A VCS prefix can make an invalid transport URL parse as an opaque URL, hiding
        // userinfo in the path where the URL credential filter cannot recognize it.
        for (url, expected) in [
            ("https:secret@example.org/repo", false),
            ("https:/secret@example.org/repo", false),
            ("ssh:///repo", false),
            ("file://localhost/repo", true),
            ("file:/repo", true),
            ("ssh://git@example.org/repo", true),
        ] {
            let json = serde_json::json!({"url": url, "vcs_info": {"vcs": "git", "commit_id": "a".repeat(40)}});
            let (metadata, _) = read_direct_url_json(json.to_string().as_bytes())?;
            assert_eq!(metadata.for_report().is_some(), expected, "{url}");
        }
        Ok(())
    }

    #[test]
    fn vcs_serialization_strips_userinfo_and_retains_query() -> Result<()> {
        let (metadata, _) = read_direct_url_json(
            br#"{"url":"https://user:password@example.com/project.git?sig=signature&download=1","vcs_info":{"vcs":"git","commit_id":"abcdef","requested_revision":"main","git_lfs":true},"subdirectory":"src","path":"dist/project.whl"}"#.as_slice(),
        )?;

        assert_eq!(SafeUrl::from(&metadata).password(), Some("password"));
        assert_eq!(
            SafeUrl::from(&metadata).as_str(),
            "git+https://user:password@example.com/project.git@abcdef?sig=signature&download=1#subdirectory=src&lfs=true&path=dist/project.whl"
        );
        insta::assert_json_snapshot!(metadata, @r#"
        {
          "url": "https://example.com/project.git?sig=signature&download=1",
          "vcs_info": {
            "vcs": "git",
            "commit_id": "abcdef",
            "requested_revision": "main",
            "git_lfs": true
          },
          "subdirectory": "src",
          "path": "dist/project.whl"
        }
        "#);
        Ok(())
    }

    #[test]
    fn vcs_serialization_retains_passwordless_git_username() -> Result<()> {
        let (metadata, _) = read_direct_url_json(
            br#"{"url":"https://git@example.com/project.git","vcs_info":{"vcs":"git"}}"#.as_slice(),
        )?;
        insta::assert_json_snapshot!(metadata, @r#"
        {
          "url": "https://git@example.com/project.git",
          "vcs_info": {
            "vcs": "git"
          }
        }
        "#);
        Ok(())
    }

    #[test]
    fn vcs_url_round_trip_retains_kind() -> Result<()> {
        let metadata = DirectUrl::VcsUrl {
            url: VcsUrl::parse(
                "https://example.com/repo",
                VcsInfo {
                    vcs: VcsKind::Hg,
                    commit_id: Some("abcdef".to_string()),
                    requested_revision: Some("default".to_string()),
                    git_lfs: None,
                },
            )?,
            subdirectory: None,
            path: None,
        };
        insta::assert_json_snapshot!(metadata, @r#"
        {
          "url": "https://example.com/repo",
          "vcs_info": {
            "vcs": "hg",
            "commit_id": "abcdef",
            "requested_revision": "default"
          }
        }
        "#);

        let json = serde_json::to_vec(&metadata)?;
        let (reconstructed, url) = read_direct_url_json(json.as_slice())?;
        assert_eq!(reconstructed, metadata);
        assert_eq!(url.as_str(), "hg+https://example.com/repo@abcdef");
        Ok(())
    }

    #[test_case("http://EXAMPLE.com:80/repo", "git+http://EXAMPLE.com:80/repo"; "explicit_port_and_uppercase_host")]
    #[test_case("https:example.com", "git+https:example.com"; "missing_slashes")]
    #[test_case(":foo", "git+:foo"; "missing_transport_scheme")]
    fn vcs_url_uses_prefixed_parsing_rules(transport: &str, expected: &str) -> Result<()> {
        let json = serde_json::json!({"url": transport, "vcs_info": {"vcs": "git"}});
        let (metadata, _) = read_direct_url_json(json.to_string().as_bytes())?;
        assert_eq!(SafeUrl::from(&metadata).as_str(), expected);
        assert_eq!(serde_json::to_value(metadata)?, json);
        Ok(())
    }
}
