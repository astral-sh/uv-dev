use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt::{Debug, Display};
use std::hash::Hash;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arcstr::ArcStr;
use thiserror::Error;
#[cfg(feature = "unsafe-url")]
#[expect(clippy::disallowed_types, reason = "Supports the opt-in raw URL API")]
use url::Url;
use uv_cache_key::{CacheKey, CacheKeyHasher};

#[cfg_attr(not(feature = "non-pep508-extensions"), allow(unused_imports))]
use uv_fs::{normalize_absolute_path, normalize_url_path};
use uv_redacted::policy::{SerializationPolicy, Unserializable};
use uv_redacted::{ReportUrl, SafeUrl, SafeUrlError, expand_env_vars_with, redact_url_value};

use crate::Pep508Url;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum SourceKind {
    #[default]
    Declaration,
    Expanded,
    CachedLabel,
}

/// A wrapper around [`SafeUrl`] that preserves the original string.
///
/// The `From<url::Url>` implementation requires the `unsafe-url` feature.
///
/// The serialization policy is stored on the parsed URL. A [`VerbatimUrl`] with
/// the default [`Unserializable`] policy does not implement [`serde::Serialize`].
/// With the `serde` feature, URLs with [`uv_redacted::policy::Stripped`] or
/// [`uv_redacted::policy::Raw`] serialize the normalized URL and omit the original input.
///
/// ```compile_fail
/// use uv_pep508::VerbatimUrl;
///
/// fn require_serialize<T: serde::Serialize>() {}
/// // `VerbatimUrl` uses the `Unserializable` policy by default.
/// require_serialize::<VerbatimUrl>();
/// ```
///
/// `serialize` method calls through [`Deref`] also require a serializing policy:
///
/// ```compile_fail
/// use serde::Serialize;
/// use uv_pep508::VerbatimUrl;
///
/// let url = VerbatimUrl::parse_url("https://user:password@example.com")?;
/// url.serialize(serde_json::value::Serializer)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// Internal serialization requires [`uv_redacted::policy::Raw`]:
///
/// ```compile_fail
/// use uv_pep508::VerbatimUrl;
/// use uv_redacted::policy::Stripped;
///
/// let url = VerbatimUrl::parse_url("https://user:password@example.com")?
///     .with_policy(Stripped);
/// url.serialize_internal(serde_json::value::Serializer)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[cfg_attr(
    not(feature = "unsafe-url"),
    doc = r#"
Without `unsafe-url`, raw URLs cannot be converted directly to [`VerbatimUrl`]:

```compile_fail
use uv_pep508::VerbatimUrl;

let url = url::Url::parse("https://example.com").unwrap();
let _: VerbatimUrl = url.into();
```
"#
)]
#[derive(Clone, Eq)]
pub struct VerbatimUrl<P: SerializationPolicy = Unserializable> {
    /// The parsed URL.
    url: SafeUrl<P>,
    source: Source,
}

#[derive(Clone, Default, Eq, PartialEq)]
struct Input {
    /// The source declaration, or its masked label for a cached local requirement.
    text: Option<ArcStr>,
    kind: SourceKind,
    /// Whether this URL should be represented by a relative path regardless of its input.
    force_relative: bool,
}

/// Store the input inline unless a local filename includes a sensitive URL component.
#[derive(Clone, Eq, PartialEq)]
enum Source {
    Plain(Input),
    Protected(Arc<ProtectedInput>),
}

#[derive(Clone, Eq, PartialEq)]
struct ProtectedInput {
    input: Input,
    /// Sanitized URL reference relative to the resolved filename.
    file_url: String,
}

impl Source {
    fn input(&self) -> &Input {
        match self {
            Self::Plain(input) => input,
            Self::Protected(source) => &source.input,
        }
    }

    fn input_mut(&mut self) -> &mut Input {
        match self {
            Self::Plain(input) => input,
            Self::Protected(source) => &mut Arc::make_mut(source).input,
        }
    }
}

impl<P: SerializationPolicy> Debug for VerbatimUrl<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let declaration = if self.scheme() == "file" {
            self.redacted_source_url()
        } else {
            self.absolute_file_url_reference()
        };
        if let Some(declaration) = declaration {
            return f.debug_tuple("VerbatimUrl").field(&declaration).finish();
        }
        let given = self.source.input().text.as_deref().map(|given| {
            SafeUrl::parse(given).map_or_else(
                |_| Cow::Borrowed(given),
                |url| {
                    let redacted = url.to_string();
                    if redacted == url.displayable_with_credentials().to_string() {
                        Cow::Borrowed(given)
                    } else {
                        Cow::Owned(redacted)
                    }
                },
            )
        });

        f.debug_struct("VerbatimUrl")
            .field("url", &self.url)
            .field("given", &given)
            .field(
                "expanded",
                &(self.source.input().kind == SourceKind::Expanded),
            )
            .field("force_relative", &self.force_relative())
            .finish()
    }
}

impl<P: SerializationPolicy> Hash for VerbatimUrl<P> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.url.hash(state);
    }
}

impl<P: SerializationPolicy> CacheKey for VerbatimUrl<P> {
    fn cache_key(&self, state: &mut CacheKeyHasher) {
        self.url.as_str().cache_key(state);
    }
}

impl<P: SerializationPolicy> PartialEq for VerbatimUrl<P> {
    fn eq(&self, other: &Self) -> bool {
        self.url == other.url
    }
}

/// Fallback for a file URL whose original declaration is unavailable.
pub const HIDDEN_FILE_URL: &str = "file:///***";

impl VerbatimUrl {
    #[cfg(feature = "non-pep508-extensions")]
    fn from_file_url_path(
        path: &str,
        working_dir: Option<&Path>,
    ) -> Result<Self, VerbatimUrlError> {
        let path = normalize_url_path(strip_host(path));
        if let Some(working_dir) = working_dir {
            Self::from_path(path.as_ref(), working_dir)
        } else {
            Self::from_absolute_path(path.as_ref())
        }
    }

    pub(crate) fn with_parsed_input(
        self,
        given: &str,
        expanded: &str,
        #[cfg_attr(not(feature = "non-pep508-extensions"), expect(unused_variables))]
        working_dir: Option<&Path>,
    ) -> Self {
        let url = self
            .with_given(given)
            .with_expanded(were_vars_expanded(given, expanded));
        #[cfg(feature = "non-pep508-extensions")]
        if url.scheme() == "file" && expanded.contains(['?', '@']) {
            let reference = url.parsed_file_url_reference(expanded, working_dir);
            return url.with_file_url_reference(reference);
        }
        url
    }

    /// Resolve the portion of a file URL preceding the query in the same directory as
    /// the full input. Normalizing the complete filename may have removed that portion.
    #[cfg(feature = "non-pep508-extensions")]
    fn parsed_file_url_reference(
        &self,
        expanded: &str,
        working_dir: Option<&Path>,
    ) -> Option<String> {
        let location = expanded.split_once('#').map_or(expanded, |(path, _)| path);
        let (scheme, path) = split_scheme(location)?;
        let prefix = location.split_once('?').map_or(location, |(path, _)| path);
        if crate::masked_source_url(expanded).is_some_and(|s| !s.starts_with(prefix)) {
            return Some(HIDDEN_FILE_URL.to_owned());
        }
        if !scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let (path, _) = path.split_once('?')?;
        Some(
            Self::from_file_url_path(path, working_dir)
                .map(|location| location.raw().to_report_url().relative_to(self.raw()))
                .unwrap_or_else(|_| HIDDEN_FILE_URL.to_owned()),
        )
    }

    /// Parse a URL from a string.
    pub fn parse_url(given: impl AsRef<str>) -> Result<Self, VerbatimUrlError> {
        let given = given.as_ref();
        let url = SafeUrl::parse(given)?;

        Ok(Self::from_url(url))
    }

    /// Convert a [`VerbatimUrl`] from a path or a URL.
    ///
    /// If no root directory is provided, relative paths are resolved against the current working
    /// directory.
    #[cfg(feature = "non-pep508-extensions")] // PEP 508 arguably only allows absolute file URLs.
    pub fn from_url_or_path(
        input: &str,
        root_dir: Option<&Path>,
    ) -> Result<Self, VerbatimUrlError> {
        let url = match split_scheme(input) {
            Some((scheme, ..)) => {
                match Scheme::parse(scheme) {
                    Some(_) => {
                        // Ex) `https://pypi.org/simple`
                        Self::parse_url(input)?
                    }
                    None => {
                        // Ex) `C:\Users\user\index`
                        if let Some(root_dir) = root_dir {
                            Self::from_path_with_fragment(input, Some(root_dir))?
                        } else {
                            let absolute_path = std::path::absolute(input).map_err(|err| {
                                VerbatimUrlError::Absolute(input.to_string(), err)
                            })?;
                            Self::from_path_with_fragment(absolute_path, None)?
                        }
                    }
                }
            }
            None => {
                // Ex) `/Users/user/index`
                if let Some(root_dir) = root_dir {
                    Self::from_path_with_fragment(input, Some(root_dir))?
                } else {
                    let absolute_path = std::path::absolute(input)
                        .map_err(|err| VerbatimUrlError::Absolute(input.to_string(), err))?;
                    Self::from_path_with_fragment(absolute_path, None)?
                }
            }
        };
        Ok(url.with_given(input))
    }

    /// Parse a URL from an absolute or relative path.
    #[cfg(feature = "non-pep508-extensions")] // PEP 508 arguably only allows absolute file URLs.
    pub fn from_path(
        path: impl AsRef<Path>,
        base_dir: impl AsRef<Path>,
    ) -> Result<Self, VerbatimUrlError> {
        debug_assert!(base_dir.as_ref().is_absolute(), "base dir must be absolute");
        let path = path.as_ref();

        // Convert the path to an absolute path, if necessary.
        let path = if path.is_absolute() {
            Cow::Borrowed(path)
        } else {
            Cow::Owned(base_dir.as_ref().join(path))
        };

        let path = normalize_absolute_path(&path)
            .map_err(|err| VerbatimUrlError::Normalization(path.into(), err))?;

        // Convert to a URL.
        let url = SafeUrl::from_file_path(&path)
            .map_err(|()| VerbatimUrlError::UrlConversion(path.into()))?;

        Ok(Self::from_url(url))
    }

    /// Parse a URL from an absolute or relative path, including a URL fragment.
    #[cfg(feature = "non-pep508-extensions")]
    pub(crate) fn from_path_with_fragment(
        path: impl AsRef<Path>,
        base_dir: Option<&Path>,
    ) -> Result<Self, VerbatimUrlError> {
        let (path, fragment) = split_fragment(path.as_ref());
        let url = if let Some(base_dir) = base_dir {
            Self::from_path(path, base_dir)?
        } else {
            Self::from_absolute_path(path)?
        };
        Ok(url.with_url_fragment(fragment))
    }

    /// Parse a URL from an absolute path.
    pub fn from_absolute_path(path: impl AsRef<Path>) -> Result<Self, VerbatimUrlError> {
        let path = path.as_ref();

        // Error if the path is relative.
        let path = if path.is_absolute() {
            path
        } else {
            return Err(VerbatimUrlError::WorkingDirectory(path.into()));
        };

        // Normalize the path.
        let path = normalize_absolute_path(path)
            .map_err(|err| VerbatimUrlError::Normalization(path.into(), err))?;

        // Convert to a URL.
        let url = SafeUrl::from_file_path(&path)
            .unwrap_or_else(|()| panic!("path is absolute: {}", path.display()));

        Ok(Self::from_url(url))
    }

    /// Set the resolved URL to the normalized path while retaining the source declaration.
    pub fn with_normalized_path(
        mut self,
        path: impl AsRef<Path>,
    ) -> Result<Self, VerbatimUrlError> {
        self.url = Self::from_normalized_path(path)?.url;
        Ok(self)
    }

    /// Parse a URL from a normalized path.
    ///
    /// Like [`VerbatimUrl::from_absolute_path`], but skips the normalization step.
    pub fn from_normalized_path(path: impl AsRef<Path>) -> Result<Self, VerbatimUrlError> {
        let path = path.as_ref();

        // Error if the path is relative.
        let path = if path.is_absolute() {
            path
        } else {
            return Err(VerbatimUrlError::WorkingDirectory(path.into()));
        };

        // Convert to a URL.
        let url = SafeUrl::from_file_path(path)
            .unwrap_or_else(|()| panic!("path is absolute: {}", path.display()));

        Ok(Self::from_url(url))
    }
}

impl<P: SerializationPolicy> VerbatimUrl<P> {
    /// Create a [`VerbatimUrl`] from a [`SafeUrl`].
    pub fn from_url(url: SafeUrl<P>) -> Self {
        Self {
            url,
            source: Source::Plain(Input::default()),
        }
    }

    /// Change the serialization policy while retaining the original input and path preferences.
    #[must_use]
    pub fn with_policy<Q: SerializationPolicy>(self, policy: Q) -> VerbatimUrl<Q> {
        VerbatimUrl {
            url: self.url.with_policy(policy),
            source: self.source,
        }
    }

    /// Set a fragment that was provided as part of a URL.
    #[must_use]
    #[cfg(feature = "non-pep508-extensions")]
    fn with_url_fragment(mut self, fragment: Option<&str>) -> Self {
        if let Some(fragment) = fragment {
            self.url.set_fragment(Some(fragment));
        }
        self
    }

    /// Set the verbatim representation of the URL.
    #[must_use]
    pub fn with_given(mut self, given: impl AsRef<str>) -> Self {
        let input = self.source.input_mut();
        input.text = Some(ArcStr::from(given.as_ref()));
        if input.kind == SourceKind::CachedLabel {
            input.kind = SourceKind::Declaration;
        }
        self
    }

    /// Set whether this URL should be represented by a relative path regardless of its input.
    ///
    /// When `false`, preserve the original input's path preference.
    #[must_use]
    pub fn with_force_relative(mut self, force_relative: bool) -> Self {
        self.source.input_mut().force_relative = force_relative;
        self
    }

    /// Return whether this URL is forced to prefer a relative path.
    pub fn force_relative(&self) -> bool {
        self.source.input().force_relative
    }

    /// Return the URL spelling provided as input. For a requirement read
    /// from the metadata cache the input is the resolved URL.
    pub fn given(&self) -> Option<&str> {
        match self.source.input().kind {
            SourceKind::Declaration | SourceKind::Expanded => self.source.input().text.as_deref(),
            SourceKind::CachedLabel => Some(self.url.as_str()),
        }
    }

    /// Return the sanitized location relative to the resolved path for storage.
    pub fn file_url_reference(&self) -> Option<String> {
        match &self.source {
            Source::Protected(source) => Some(source.file_url.clone()),
            Source::Plain(_) => None,
        }
    }

    /// A Git requirement stores the repository separately from the reference and
    /// reconstructs a `git+file:` URL. Keep its protected `file:` location absolute.
    pub fn absolute_file_url_reference(&self) -> Option<String> {
        self.file_url_for_report().map(|url| url.to_string())
    }

    /// Restore the sanitized file URL while retaining the original input and resolved path.
    #[must_use]
    pub fn with_file_url_reference(mut self, reference: Option<String>) -> Self {
        if let Some(file_url) = reference {
            self.source = Source::Protected(Arc::new(ProtectedInput {
                input: self.source.input().clone(),
                file_url,
            }));
        }
        self
    }

    /// Construct a URL for a commit or path in the same Git repository.
    /// Its protected file location still identifies that repository.
    #[must_use]
    pub fn derive_git_url(&self, url: SafeUrl<P>) -> Self {
        Self::from_url(url).with_file_url_reference(self.absolute_file_url_reference())
    }

    /// Prepare a URL for command output, using the declared location for a local file
    /// whose resolved path contains the query.
    pub fn to_report_url(&self) -> ReportUrl {
        self.file_url_for_report()
            .unwrap_or_else(|| self.raw().to_report_url())
    }

    /// Return the declaration's protected location when a URL component becomes path text.
    pub fn file_url_for_report(&self) -> Option<ReportUrl> {
        let Source::Protected(source) = &self.source else {
            return None;
        };
        let location = self
            .url
            .join(&source.file_url)
            .ok()
            .filter(|url| url.scheme() == "file");
        Some(location.map_or_else(Self::unknown_location, SafeUrl::into_report_url))
    }

    fn unknown_location() -> ReportUrl {
        SafeUrl::parse(HIDDEN_FILE_URL)
            .expect("valid file URL")
            .into_report_url()
    }

    /// Return the masked source spelling if the original URL contains sensitive components.
    ///
    /// Normalizing a URL or converting it to a path can erase the separators that identify
    /// credentials. Diagnostics can use this spelling when reporting the derived location.
    pub fn redacted_source_url(&self) -> Option<String> {
        self.redact_source(crate::masked_source_url)
    }

    /// The protected declaration when a file URL contains a sensitive path or
    /// a fragment that may be the rest of a credential.
    pub fn redacted_path_url(&self) -> Option<String> {
        if self.scheme() != "file" {
            return self.absolute_file_url_reference();
        }
        if self.fragment().is_none() {
            return self.redacted_source_url();
        }
        self.redact_source(|url| {
            let masked = crate::masked_source_url(url)?;
            let (location, fragment) = url.split_once('#').unwrap_or((url, ""));
            // A literal '#' can split userinfo before '@' (file://host#user:pass@host).
            // Otherwise a retained fragment can identify a digest or subdirectory.
            (!masked.starts_with(location) || fragment.contains('@')).then_some(masked)
        })
    }

    /// Choose a cache label that restores the same report location. When the
    /// location is opaque, a masked declaration can still identify visible
    /// components of a directory for diagnostics about its dependencies.
    pub fn cached_path_label(&self) -> Option<String> {
        let location = self.absolute_file_url_reference();
        if location.as_deref() == Some(HIDDEN_FILE_URL)
            && let Some(label) = self.redacted_path_url()
            && Self::cached_file_url(&label).is_none()
        {
            return Some(label);
        }
        location.or_else(|| self.redacted_path_url())
    }

    /// Cached locations are normalized absolute URLs. A declaration may still
    /// contain an unexpanded variable or a nested authority.
    fn cached_file_url(label: &str) -> Option<ReportUrl> {
        let path = label.strip_prefix("file:///")?;
        if label == HIDDEN_FILE_URL || path.contains("${") || path.contains("://") {
            return None;
        }
        SafeUrl::parse(label).ok().map(SafeUrl::into_report_url)
    }

    /// Restore a [`Self::cached_path_label`] from cached metadata.
    /// Generated requirements continue to identify the resolved file.
    pub fn restore_path_label(&mut self, label: &str) {
        if self.scheme() == "file" {
            let file_url = Self::cached_file_url(label).map(|url| url.relative_to(self.raw()));
            self.source = Source::Protected(Arc::new(ProtectedInput {
                input: Input {
                    text: Some(ArcStr::from(label)),
                    kind: SourceKind::CachedLabel,
                    force_relative: self.force_relative(),
                },
                file_url: file_url.unwrap_or_else(|| HIDDEN_FILE_URL.to_owned()),
            }));
        }
    }

    /// Display a derived path using its declaration when normalization has erased sensitive
    /// URL components.
    pub fn display_path<'a>(&'a self, path: &'a Path) -> impl std::fmt::Display + 'a {
        std::fmt::from_fn(move |formatter| match self.redacted_source_url() {
            Some(declaration) => write!(formatter, "{}", declaration.escape_debug()),
            None => write!(formatter, "{}", path.display()),
        })
    }

    fn redact_source(&self, redact: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        self.source
            .input()
            .text
            .as_deref()
            .and_then(|source| match self.source.input().kind {
                SourceKind::Declaration => redact(source),
                SourceKind::Expanded => redact_expanded_source(source, redact),
                SourceKind::CachedLabel => Some(source.to_owned()),
            })
            .or_else(|| self.file_url_for_report().map(|url| url.to_string()))
    }

    /// Return whether this URL should be represented by a relative path.
    ///
    /// If the URL was a PEP 508 URL which contained environment variable references which were
    /// expanded, this function returns true to preserve existing usecases which may rely on
    /// things like `${PWD}` or `${PROJECT_ROOT}`.
    pub fn prefers_relative(&self) -> bool {
        let Some(given) = self.given() else {
            return true;
        };
        if self.source.input().kind == SourceKind::Expanded || self.force_relative() {
            return true;
        }

        if let Some((scheme, _)) = split_scheme(given)
            && let Some(parsed_scheme) = Scheme::parse(scheme)
        {
            return !parsed_scheme.is_file();
        }

        !Path::new(given).is_absolute()
    }

    /// Set the "given value contained variables which were expanded" flag.
    ///
    /// Intended to only be used by the URL parser implementations.
    #[must_use]
    pub(crate) fn with_expanded(mut self, expanded: bool) -> Self {
        self.source.input_mut().kind = if expanded {
            SourceKind::Expanded
        } else {
            SourceKind::Declaration
        };
        self
    }

    /// Return the underlying [`SafeUrl`].
    pub fn raw(&self) -> &SafeUrl<P> {
        &self.url
    }

    /// Convert a [`VerbatimUrl`] into a [`SafeUrl`].
    pub fn to_url(&self) -> SafeUrl<P> {
        self.url.clone()
    }

    /// Convert the [`VerbatimUrl`] into a [`SafeUrl`].
    ///
    /// To pass the result to an API that requires [`url::Url`], call [`SafeUrl::into_unsafe_url`].
    /// Direct conversion to [`url::Url`] using [`From`] is not supported:
    ///
    /// ```compile_fail
    /// use uv_pep508::VerbatimUrl;
    ///
    /// let url = VerbatimUrl::parse_url("https://example.com")?;
    /// let _: url::Url = url.into();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn into_url(self) -> SafeUrl<P> {
        self.url
    }

    /// Return the underlying [`Path`], if the URL is a file URL.
    #[cfg(feature = "non-pep508-extensions")]
    pub fn as_path(&self) -> Result<PathBuf, VerbatimUrlError> {
        self.url
            .to_file_path()
            .map_err(|()| VerbatimUrlError::PathConversion(Box::new(self.url.as_url().clone())))
    }
}

impl<P: SerializationPolicy> Ord for VerbatimUrl<P> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.url.cmp(&other.url)
    }
}

impl<P: SerializationPolicy> PartialOrd for VerbatimUrl<P> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::str::FromStr for VerbatimUrl {
    type Err = VerbatimUrlError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_url(s).map(|url| url.with_given(s))
    }
}

impl<P: SerializationPolicy> std::fmt::Display for VerbatimUrl<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(declaration) = self.redacted_path_url() {
            let location = declaration
                .split_once(['?', '#'])
                .map_or(declaration.as_str(), |(location, _)| location);
            return write!(f, "{}", location.escape_debug());
        }
        std::fmt::Display::fmt(&self.url, f)
    }
}

impl<P: SerializationPolicy> Deref for VerbatimUrl<P> {
    type Target = SafeUrl<P>;

    fn deref(&self) -> &Self::Target {
        &self.url
    }
}

#[cfg(feature = "unsafe-url")]
#[expect(clippy::disallowed_types, reason = "Supports the opt-in raw URL API")]
impl From<Url> for VerbatimUrl {
    fn from(url: Url) -> Self {
        Self::from_url(SafeUrl::from_url(url))
    }
}

impl<P: SerializationPolicy> From<SafeUrl<P>> for VerbatimUrl<P> {
    fn from(url: SafeUrl<P>) -> Self {
        Self::from_url(url)
    }
}

#[cfg(feature = "serde")]
impl<'de, P: SerializationPolicy> serde::Deserialize<'de> for VerbatimUrl<P> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let url = SafeUrl::<P>::deserialize(deserializer)?;
        Ok(Self::from_url(url))
    }
}

#[cfg(feature = "serde")]
impl<P: SerializationPolicy> serde::Serialize for VerbatimUrl<P>
where
    SafeUrl<P>: serde::Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.url.serialize(serializer)
    }
}

impl Pep508Url for VerbatimUrl {
    type Err = VerbatimUrlError;

    fn display_for_serialization(&self) -> impl Display {
        self.raw()
    }

    /// Create a [`VerbatimUrl`] to represent a PEP 508 requirement.
    ///
    /// Any environment variables in the URL will be expanded.
    #[cfg_attr(not(feature = "non-pep508-extensions"), allow(unused_variables))]
    fn parse_url(url: &str, working_dir: Option<&Path>) -> Result<Self, Self::Err> {
        // Expand environment variables in the URL.
        let expanded = expand_env_vars(url);

        #[cfg(feature = "non-pep508-extensions")]
        let path_error = |error| crate::redact_url_error::<Self>(error, &expanded, true);

        let scheme = split_scheme(&expanded)
            .and_then(|(scheme, path)| Scheme::parse(scheme).map(|scheme| (scheme, path)));
        let parsed = match scheme {
            #[cfg(feature = "non-pep508-extensions")]
            Some((Scheme::File, path)) => {
                let (path, fragment) = path
                    .split_once('#')
                    .map_or((path, None), |(path, fragment)| (path, Some(fragment)));
                Self::from_file_url_path(path, working_dir)
                    .map_err(path_error)?
                    .with_url_fragment(fragment)
            }
            Some(_) => Self::parse_url(expanded.as_ref())?,
            #[cfg(feature = "non-pep508-extensions")]
            None => {
                Self::from_path_with_fragment(expanded.as_ref(), working_dir).map_err(path_error)?
            }
            #[cfg(not(feature = "non-pep508-extensions"))]
            None => return Err(Self::Err::NotAUrl(expanded.to_string())),
        };
        Ok(parsed.with_parsed_input(url, &expanded, working_dir))
    }

    fn with_redacted_url(mut error: Self::Err, masked: String, _local: bool) -> Self::Err {
        // Path conversion can strip the scheme that identifies URL credentials.
        if let VerbatimUrlError::WorkingDirectory(path)
        | VerbatimUrlError::UrlConversion(path)
        | VerbatimUrlError::Normalization(path, _) = &mut error
        {
            path.set_redacted_label(masked);
        }
        error
    }

    fn displayable_with_credentials(&self) -> impl Display {
        self.url.displayable_with_credentials()
    }
}

/// A rejected filesystem path and its optional protected display label.
pub struct RejectedPath {
    path: Box<Path>,
    label: Option<Box<str>>,
}

impl RejectedPath {
    /// Display the supplied redacted label while retaining the checked path.
    pub fn set_redacted_label(&mut self, label: String) {
        self.label = Some(label.into_boxed_str());
    }
}

impl<P: Into<PathBuf>> From<P> for RejectedPath {
    fn from(path: P) -> Self {
        Self {
            path: path.into().into_boxed_path(),
            label: None,
        }
    }
}

impl AsRef<Path> for RejectedPath {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Display for RejectedPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(source) = &self.label {
            f.write_str(source)
        } else {
            f.write_str(&redact_url_value(&self.path.to_string_lossy()))
        }
    }
}

impl Debug for RejectedPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Debug::fmt(&self.to_string(), f)
    }
}

/// An error that can occur when parsing a [`VerbatimUrl`].
#[derive(Error, Debug)]
pub enum VerbatimUrlError {
    /// Failed to parse a URL.
    #[error(transparent)]
    Url(#[from] SafeUrlError),

    /// Received a relative path, but no working directory was provided.
    #[error("relative path without a working directory: {0}")]
    WorkingDirectory(RejectedPath),

    /// Received a path that could not be converted to a URL.
    #[error("path could not be converted to a URL: {0}")]
    UrlConversion(RejectedPath),

    /// Received a URL that could not be converted to a path.
    #[error("URL could not be converted to a path: {}", redact_url_value(&.0.to_string()))]
    PathConversion(Box<SafeUrl>),

    /// Received a path that could not be normalized.
    #[error("path could not be normalized: {0}")]
    Normalization(RejectedPath, #[source] std::io::Error),

    /// Received a path that could not be converted to an absolute path.
    #[error("path could not be converted to an absolute path: {}", redact_url_value(.0))]
    Absolute(String, #[source] std::io::Error),

    /// Received a path that could not be normalized.
    #[cfg(not(feature = "non-pep508-extensions"))]
    #[error("Not a URL (missing scheme): {}", redact_url_value(.0))]
    NotAUrl(String),
}

/// Expand all available environment variables.
///
/// This is modeled off of pip's environment variable expansion, which states:
///
///   The only allowed format for environment variables defined in the
///   requirement file is `${MY_VARIABLE_1}` to ensure two things:
///
///   1. Strings that contain a `$` aren't accidentally (partially) expanded.
///   2. Ensure consistency across platforms for requirement files.
///
///   ...
///
///   Valid characters in variable names follow the `POSIX standard
///   <http://pubs.opengroup.org/onlinepubs/9699919799/>`_ and are limited
///   to uppercase letter, digits and the `_` (underscore).
pub fn expand_env_vars(s: &str) -> Cow<'_, str> {
    expand_env_vars_with(s, |_, _| {})
}

/// Recognize credentials after expansion and mask literal bytes in the declaration.
/// `redact` must preserve UTF-8 byte offsets. A substituted value is represented
/// by its variable name even when it supplies the entire URL.
pub(crate) fn redact_expanded_source(
    input: &str,
    redact: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    let mut substitutions = Vec::new();
    let expanded = expand_env_vars_with(input, |range, variable| {
        substitutions.push((range, variable));
    });
    let masked = redact(&expanded)?;
    if substitutions.is_empty() {
        return Some(masked);
    }

    let mut result = String::with_capacity(input.len());
    let mut cursor = 0;
    for (range, variable) in substitutions {
        result.push_str(&masked[cursor..range.start]);
        result.push_str(variable);
        cursor = range.end;
    }
    result.push_str(&masked[cursor..]);
    Some(result)
}

/// Returns `true` if [`expand_env_vars`] changed the given value.
///
/// Note: If a variable named `FOO` expands to `${FOO}` then this will produce a false negative.
/// This seems like too much of a corner case to justify trying to fix it.
pub(crate) fn were_vars_expanded(given: &str, expanded: &str) -> bool {
    expanded != given
}

/// Like [`url::Url::parse`], but only splits the scheme. Derived from the `url` crate.
pub fn split_scheme(s: &str) -> Option<(&str, &str)> {
    /// <https://url.spec.whatwg.org/#c0-controls-and-space>
    #[inline]
    fn c0_control_or_space(ch: char) -> bool {
        ch <= ' ' // U+0000 to U+0020
    }

    /// <https://url.spec.whatwg.org/#ascii-alpha>
    #[inline]
    fn ascii_alpha(ch: char) -> bool {
        ch.is_ascii_alphabetic()
    }

    // Trim control characters and spaces from the start and end.
    let s = s.trim_matches(c0_control_or_space);
    if s.is_empty() || !s.starts_with(ascii_alpha) {
        return None;
    }

    // Find the `:` following any alpha characters.
    let mut iter = s.char_indices();
    let end = loop {
        match iter.next() {
            Some((_i, 'a'..='z' | 'A'..='Z' | '0'..='9' | '+' | '-' | '.')) => {}
            Some((i, ':')) => break i,
            _ => return None,
        }
    };

    let scheme = &s[..end];
    let rest = &s[end + 1..];
    Some((scheme, rest))
}

/// Strip the `file://localhost/` host from a file path.
#[cfg(feature = "non-pep508-extensions")]
pub(crate) fn strip_host(path: &str) -> &str {
    // Ex) `file://localhost/...`.
    if let Some(path) = path
        .strip_prefix("//localhost")
        .filter(|path| path.starts_with('/'))
    {
        return path;
    }

    // Ex) `file:///...`.
    if let Some(path) = path.strip_prefix("//") {
        return path;
    }

    path
}

/// Returns `true` if a URL looks like a reference to a Git repository (e.g., `https://github.com/user/repo.git`).
pub fn looks_like_git_repository<P: SerializationPolicy>(url: &SafeUrl<P>) -> bool {
    matches!(
        url.host_str(),
        Some("github.com" | "gitlab.com" | "bitbucket.org")
    ) && Path::new(url.path())
        .extension()
        .is_none_or(|ext| ext.eq_ignore_ascii_case("git"))
        && url
            .path_segments()
            .is_some_and(|segments| segments.count() == 2)
}

/// Split the fragment from a URL.
///
/// For example, given `file:///home/ferris/project/scripts#hash=somehash`, returns
/// `("/home/ferris/project/scripts", Some("hash=somehash"))`.
#[cfg(feature = "non-pep508-extensions")]
fn split_fragment(path: &Path) -> (Cow<'_, Path>, Option<&str>) {
    let Some(s) = path.to_str() else {
        return (Cow::Borrowed(path), None);
    };

    let Some((path, fragment)) = s.split_once('#') else {
        return (Cow::Borrowed(path), None);
    };

    (Cow::Owned(PathBuf::from(path)), Some(fragment))
}

/// A supported URL scheme for PEP 508 direct-URL requirements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scheme {
    /// `file://...`
    File,
    /// `git+{transport}://...` as git supports arbitrary transports through gitremote-helpers
    Git(String),
    /// `bzr+http://...`
    BzrHttp,
    /// `bzr+https://...`
    BzrHttps,
    /// `bzr+ssh://...`
    BzrSsh,
    /// `bzr+sftp://...`
    BzrSftp,
    /// `bzr+ftp://...`
    BzrFtp,
    /// `bzr+lp://...`
    BzrLp,
    /// `bzr+file://...`
    BzrFile,
    /// `hg+file://...`
    HgFile,
    /// `hg+http://...`
    HgHttp,
    /// `hg+https://...`
    HgHttps,
    /// `hg+ssh://...`
    HgSsh,
    /// `hg+static-http://...`
    HgStaticHttp,
    /// `svn+ssh://...`
    SvnSsh,
    /// `svn+http://...`
    SvnHttp,
    /// `svn+https://...`
    SvnHttps,
    /// `svn+svn://...`
    SvnSvn,
    /// `svn+file://...`
    SvnFile,
    /// `http://...`
    Http,
    /// `https://...`
    Https,
}

impl Scheme {
    /// Determine the [`Scheme`] from the given string, if possible.
    pub fn parse(s: &str) -> Option<Self> {
        if let Some(("git", transport)) = s.split_once('+') {
            return Some(Self::Git(transport.into()));
        }
        match s {
            "file" => Some(Self::File),
            "bzr+http" => Some(Self::BzrHttp),
            "bzr+https" => Some(Self::BzrHttps),
            "bzr+ssh" => Some(Self::BzrSsh),
            "bzr+sftp" => Some(Self::BzrSftp),
            "bzr+ftp" => Some(Self::BzrFtp),
            "bzr+lp" => Some(Self::BzrLp),
            "bzr+file" => Some(Self::BzrFile),
            "hg+file" => Some(Self::HgFile),
            "hg+http" => Some(Self::HgHttp),
            "hg+https" => Some(Self::HgHttps),
            "hg+ssh" => Some(Self::HgSsh),
            "hg+static-http" => Some(Self::HgStaticHttp),
            "svn+ssh" => Some(Self::SvnSsh),
            "svn+http" => Some(Self::SvnHttp),
            "svn+https" => Some(Self::SvnHttps),
            "svn+svn" => Some(Self::SvnSvn),
            "svn+file" => Some(Self::SvnFile),
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            _ => None,
        }
    }

    /// Returns `true` if the scheme is a file scheme.
    fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }
}

impl std::fmt::Display for Scheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File => write!(f, "file"),
            Self::Git(transport) => write!(f, "git+{transport}"),
            Self::BzrHttp => write!(f, "bzr+http"),
            Self::BzrHttps => write!(f, "bzr+https"),
            Self::BzrSsh => write!(f, "bzr+ssh"),
            Self::BzrSftp => write!(f, "bzr+sftp"),
            Self::BzrFtp => write!(f, "bzr+ftp"),
            Self::BzrLp => write!(f, "bzr+lp"),
            Self::BzrFile => write!(f, "bzr+file"),
            Self::HgFile => write!(f, "hg+file"),
            Self::HgHttp => write!(f, "hg+http"),
            Self::HgHttps => write!(f, "hg+https"),
            Self::HgSsh => write!(f, "hg+ssh"),
            Self::HgStaticHttp => write!(f, "hg+static-http"),
            Self::SvnSsh => write!(f, "svn+ssh"),
            Self::SvnHttp => write!(f, "svn+http"),
            Self::SvnHttps => write!(f, "svn+https"),
            Self::SvnSvn => write!(f, "svn+svn"),
            Self::SvnFile => write!(f, "svn+file"),
            Self::Http => write!(f, "http"),
            Self::Https => write!(f, "https"),
        }
    }
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;
    #[cfg(feature = "serde")]
    use uv_redacted::policy::{Raw, Stripped};

    use super::*;

    #[test]
    #[cfg(feature = "unsafe-url")]
    #[expect(clippy::disallowed_types, reason = "Exercises the opt-in raw URL API")]
    fn from_raw_url() {
        let raw = Url::parse("https://user:password@EXAMPLE.COM/demo.whl?sig=signature").unwrap();
        let url = VerbatimUrl::from(raw);
        assert_eq!(
            url.raw().as_str(),
            "https://user:password@example.com/demo.whl?sig=signature"
        );
        assert_eq!(url.given(), None);
        assert_snapshot!(url, @"https://user:****@example.com/demo.whl?sig=****");
    }

    #[test]
    #[cfg(feature = "serde")]
    fn serialization_policy_retains_verbatim_input() -> Result<(), Box<dyn std::error::Error>> {
        let input = "https://user:password@EXAMPLE.COM/file.whl?sig=abc%2Bdef%3D";
        let url = VerbatimUrl::parse_url(input)?
            .with_given(input)
            .with_force_relative(true)
            .with_policy(Stripped);
        assert_eq!(url.given(), Some(input));
        assert!(url.force_relative());
        assert_eq!(url.password(), Some("password"));
        assert_snapshot!(serde_json::to_string(&url)?, @r#""https://example.com/file.whl?sig=abc%2Bdef%3D""#);

        let url = url.with_policy(Raw);
        assert_eq!(url.given(), Some(input));
        assert!(url.force_relative());
        assert_snapshot!(serde_json::to_string(&url)?, @r#""https://user:password@example.com/file.whl?sig=abc%2Bdef%3D""#);
        let roundtrip: VerbatimUrl<Raw> = serde_json::from_str(&serde_json::to_string(&url)?)?;
        assert_eq!(roundtrip.raw(), url.raw());
        assert_eq!(roundtrip.given(), None);
        Ok(())
    }

    #[test]
    #[cfg(feature = "non-pep508-extensions")]
    fn as_path_non_file_url() -> Result<(), VerbatimUrlError> {
        let url: VerbatimUrl = "https://user:password@example.com".parse()?;
        assert_snapshot!(url.as_path().expect_err("HTTPS URL is not a file path"), @"URL could not be converted to a path: https://user:****@example.com/");

        Ok(())
    }

    #[test]
    #[cfg(all(windows, feature = "non-pep508-extensions"))]
    fn as_path_localhost_unc() -> Result<(), VerbatimUrlError> {
        let url = VerbatimUrl::from_absolute_path(r"\\localhost\share\package")?;
        assert_snapshot!(url.as_path().expect_err("localhost URL has no drive letter"), @"URL could not be converted to a path: file://localhost/share/package");

        Ok(())
    }

    #[test]
    fn redact_across_variable_expansions() {
        temp_env::with_vars(
            [
                ("UV_TEST_URL", Some("htp://user:")),
                ("UV_TEST_SUFFIX", Some("word")),
                ("UV_TEST_DIRECTORY", Some("私")),
            ],
            || {
                let input = "${UV_TEST_URL}paß${UV_TEST_SUFFIX}@host/${UV_TEST_DIRECTORY}";
                let masked = super::redact_expanded_source(input, crate::masked_source_url);
                assert_eq!(
                    masked.as_deref(),
                    Some("${UV_TEST_URL}****${UV_TEST_SUFFIX}@host/${UV_TEST_DIRECTORY}")
                );
            },
        );
    }

    #[test]
    fn forced_relative_overrides_absolute_spelling() -> Result<(), VerbatimUrlError> {
        let absolute: VerbatimUrl = "file:///path/to/distribution".parse()?;
        let relative = absolute.clone().with_force_relative(true);

        assert!(relative.prefers_relative());
        assert_eq!(absolute, relative);
        assert!(!relative.with_force_relative(false).prefers_relative());

        Ok(())
    }

    #[test]
    fn scheme() {
        assert_eq!(
            split_scheme("file:///home/ferris/project/scripts"),
            Some(("file", "///home/ferris/project/scripts"))
        );
        assert_eq!(
            split_scheme("file:home/ferris/project/scripts"),
            Some(("file", "home/ferris/project/scripts"))
        );
        assert_eq!(
            split_scheme("https://example.com"),
            Some(("https", "//example.com"))
        );
        assert_eq!(split_scheme("https:"), Some(("https", "")));
    }

    #[test]
    #[cfg(feature = "non-pep508-extensions")]
    fn fragment() {
        assert_eq!(
            split_fragment(Path::new(
                "file:///home/ferris/project/scripts#hash=somehash"
            )),
            (
                Cow::Owned(PathBuf::from("file:///home/ferris/project/scripts")),
                Some("hash=somehash")
            )
        );
        assert_eq!(
            split_fragment(Path::new("file:home/ferris/project/scripts#hash=somehash")),
            (
                Cow::Owned(PathBuf::from("file:home/ferris/project/scripts")),
                Some("hash=somehash")
            )
        );
        assert_eq!(
            split_fragment(Path::new("/home/ferris/project/scripts#hash=somehash")),
            (
                Cow::Owned(PathBuf::from("/home/ferris/project/scripts")),
                Some("hash=somehash")
            )
        );
        assert_eq!(
            split_fragment(Path::new("file:///home/ferris/project/scripts")),
            (
                Cow::Borrowed(Path::new("file:///home/ferris/project/scripts")),
                None
            )
        );
        assert_eq!(
            split_fragment(Path::new("")),
            (Cow::Borrowed(Path::new("")), None)
        );
    }

    #[test]
    fn hash_in_path() {
        let assert_path = |url: VerbatimUrl, path: &Path| {
            assert_eq!(url.fragment(), None);
            assert_eq!(url.to_file_path().unwrap(), path);
            assert!(url.as_str().ends_with("scripts%23hash=somehash"));
        };

        let path = std::path::absolute("scripts#hash=somehash").unwrap();
        assert_path(VerbatimUrl::from_absolute_path(&path).unwrap(), &path);
        assert_path(VerbatimUrl::from_normalized_path(&path).unwrap(), &path);

        #[cfg(feature = "non-pep508-extensions")]
        {
            let base_dir = std::env::current_dir().unwrap();
            let path = base_dir.join("scripts#hash=somehash");
            assert_path(
                VerbatimUrl::from_path("scripts#hash=somehash", base_dir).unwrap(),
                &path,
            );
        }
    }

    #[test]
    fn git_repository() {
        let url = SafeUrl::parse("https://github.com/user/repo.git").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://gitlab.com/user/repo.git").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://bitbucket.org/user/repo.git").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/user/repo").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://example.com/user/repo.git").unwrap();
        assert!(!looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/user").unwrap();
        assert!(!looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/user/repo.zip").unwrap();
        assert!(!looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/").unwrap();
        assert!(!looks_like_git_repository(&url));

        let url = SafeUrl::parse_relaxed("").unwrap_err();
        assert_eq!(url.to_string(), "relative URL without a base");

        let url = SafeUrl::parse_relaxed("github.com/user/repo.git").unwrap_err();
        assert_eq!(url.to_string(), "relative URL without a base");

        let url = SafeUrl::parse("https://github.com/user/repo/extra.git").unwrap();
        assert!(!looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/user/repo.GIT").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/user/repo.git?foo=bar").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/user/repo.git#readme").unwrap();
        assert!(looks_like_git_repository(&url));

        let url = SafeUrl::parse("https://github.com/pypa/pip/archive/1.3.1.zip#sha1=da9234ee9982d4bbb3c72346a6de940a148ea686").unwrap();
        assert!(!looks_like_git_repository(&url));
    }

    #[test]
    fn parse_url_ambiguous() {
        assert_snapshot!(
            VerbatimUrl::parse_url("https://user/name:password@domain/a/b/c").unwrap_err().to_string(),
            @"ambiguous credentials in URL. Percent-encode special characters in the username and password"
        );

        assert_snapshot!(
            VerbatimUrl::parse_url("https://user\\name:password@domain/a/b/c").unwrap_err().to_string(),
            @"ambiguous credentials in URL. Percent-encode special characters in the username and password"
        );

        assert_snapshot!(
            VerbatimUrl::parse_url("https://user#name:password@domain/a/b/c").unwrap_err().to_string(),
            @"ambiguous credentials in URL. Percent-encode special characters in the username and password"
        );

        assert_snapshot!(
            VerbatimUrl::parse_url("https://user.com/name:password@domain/a/b/c").unwrap_err().to_string(),
            @"ambiguous credentials in URL. Percent-encode special characters in the username and password"
        );
    }

    #[test]
    fn env_vars() {
        temp_env::with_vars(
            [
                ("FOO", None),
                ("BAR", Some("bar")),
                ("BAZ", Some("baz")),
                ("Not-Valid", Some("Not-Valid")),
                ("TEST_1", Some("Test 1")),
                ("1", Some("one")),
                ("EMPTY", Some("")),
                ("LITERAL", Some("${BAR}")),
                ("PROJECT_ROOT", None),
            ],
            || {
                // Basic
                assert_eq!(expand_env_vars(""), Cow::Borrowed(""));
                assert_eq!(expand_env_vars("test"), Cow::Borrowed("test"));
                assert_eq!(expand_env_vars("$"), Cow::Borrowed("$"));

                // Invalid
                assert_eq!(expand_env_vars("$FOO"), Cow::Borrowed("$FOO"));
                assert_eq!(expand_env_vars("$BAR"), Cow::Borrowed("$BAR"));
                assert_eq!(expand_env_vars("${BAR"), Cow::Borrowed("${BAR"));
                assert_eq!(expand_env_vars("$BAR}"), Cow::Borrowed("$BAR}"));
                assert_eq!(expand_env_vars("${ BAR }"), Cow::Borrowed("${ BAR }"));
                assert_eq!(
                    expand_env_vars("${Not-Valid}"),
                    Cow::Borrowed("${Not-Valid}")
                );
                assert_eq!(expand_env_vars("${}"), Cow::Borrowed("${}"));
                assert_eq!(expand_env_vars("${BÁR}"), Cow::Borrowed("${BÁR}"));

                // Missing
                assert_eq!(expand_env_vars("${FOO}"), "${FOO}");

                // Case sensitive
                assert_eq!(expand_env_vars("${bar}"), "${bar}");

                // One variable referenced
                assert_eq!(expand_env_vars("${BAR}"), "bar");
                assert_eq!(expand_env_vars("foo ${BAR}"), "foo bar");
                assert_eq!(expand_env_vars("foo ${BAR} baz"), "foo bar baz");
                assert_eq!(expand_env_vars("foo ${BAR} baz ${BAR}"), "foo bar baz bar");

                // Two variables referenced
                assert_eq!(expand_env_vars("${FOO} ${BAR} ${BAZ}"), "${FOO} bar baz");
                assert_eq!(expand_env_vars("<${BAR}-${BAZ}>"), "<bar-baz>");
                assert_eq!(
                    expand_env_vars("${FOO}${BAR}${BAZ}${FOO}${BAR}${BAZ}"),
                    "${FOO}barbaz${FOO}barbaz"
                );

                // Weird
                assert_eq!(expand_env_vars("${${TEST_1}}"), "${Test 1}");
                assert_eq!(expand_env_vars("${INVALID-${BAR}}"), "${INVALID-bar}");
                assert_eq!(expand_env_vars("é${BAR}🦀${BAZ}"), "ébar🦀baz");
                assert_eq!(expand_env_vars("${BAR}${BAZ"), "bar${BAZ");
                assert_eq!(expand_env_vars("${1}"), "one");
                assert_eq!(expand_env_vars("${EMPTY}"), "");
                assert_eq!(expand_env_vars("${LITERAL}"), "${BAR}");

                // PROJECT_ROOT
                let cwd = std::env::current_dir().unwrap();
                let cwd = cwd.to_string_lossy();

                assert_eq!(
                    expand_env_vars("${PROJECT_ROOT}/file"),
                    format!("{cwd}/file")
                );
                assert_eq!(
                    expand_env_vars("$PROJECT_ROOT/file.txt"),
                    Cow::Borrowed("$PROJECT_ROOT/file.txt")
                );

                assert_eq!(
                    expand_env_vars("${FOO} ${BAR} ${PROJECT_ROOT} ${BAZ}"),
                    format!("${{FOO}} bar {cwd} baz")
                );
            },
        );
    }
}
