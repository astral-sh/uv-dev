use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt::{Debug, Display};
use std::hash::Hash;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arcstr::ArcStr;
use itertools::Itertools;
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
    LockedPath,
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
    /// The protected directory from which this local dependency was resolved.
    directory_origin: Option<Arc<DirectoryOrigin>>,
}

#[derive(Clone, Default, Eq, PartialEq)]
struct Input {
    /// The source declaration, or its masked label for a cached local requirement.
    text: Option<ArcStr>,
    kind: SourceKind,
    /// Whether this URL should be represented by a relative path regardless of its input.
    force_relative: bool,
}

/// Declared locations of workspace members and local dependencies.
#[derive(Clone, Default)]
pub struct DirectoryOrigins(Arc<DirectoryIndex>);

#[derive(Clone, Default)]
struct DirectoryIndex {
    paths: BTreeMap<PathBuf, DirectoryLocation>,
    declared_names: DirectoryMask,
    /// Additional components inherited along local metadata edges.
    referrers: BTreeMap<PathBuf, Arc<DirectoryOrigin>>,
}

/// Multiple declarations can identify a directory or its protected prefix.
#[derive(Clone)]
struct DirectoryLocation {
    /// The original declaration determines precedence across concurrent reads.
    declaration: Arc<DirectoryOrigin>,
    /// Components concealed by any declaration of this location.
    protected: Arc<DirectoryOrigin>,
    kind: LocationKind,
}

/// Prefer the current spelling of a directory as it is discovered during validation.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum LocationKind {
    Member,
    Dependency,
    Recorded,
}

impl DirectoryLocation {
    fn priority(&self, path: &Path) -> (bool, bool, LocationKind, &DirectoryOrigin) {
        (
            self.kind == LocationKind::Recorded,
            self.declaration.directory != *path,
            self.kind,
            &self.declaration,
        )
    }
}

impl DirectoryOrigins {
    /// Record a member and other paths sharing a protected component of its location.
    pub fn insert(&mut self, path: &Path, origin: &Arc<DirectoryOrigin>) {
        self.insert_location(path, origin, LocationKind::Member);
    }

    /// Identify a path by its saved location until a live declaration names that directory.
    pub fn insert_recorded(&mut self, path: &Path, origin: &Arc<DirectoryOrigin>) {
        self.insert_location(path, origin, LocationKind::Recorded);
    }

    fn insert_location(&mut self, path: &Path, origin: &Arc<DirectoryOrigin>, kind: LocationKind) {
        let path = uv_fs::normalize_path(path);
        for scope in std::iter::once(path.as_ref()).chain(origin.mask.prefix.as_deref()) {
            self.register(scope, origin, kind);
        }
        self.index_names(origin, kind);
    }

    /// Index a declared dependency. An inherited location can cover a repeated
    /// protected component in a different part of the tree.
    pub fn insert_dependency(
        &mut self,
        path: &Path,
        origin: Option<&Arc<DirectoryOrigin>>,
        referrer: Option<&Arc<DirectoryOrigin>>,
    ) {
        let path = uv_fs::normalize_path(path);
        if let Some(origin) = origin {
            for scope in std::iter::once(origin.directory.as_path())
                .chain(origin.mask.prefix.as_deref())
                .chain(origin.repeated_prefix(&path))
            {
                self.register(scope, origin, LocationKind::Dependency);
            }
            self.index_names(origin, LocationKind::Dependency);
        }
        for source in origin.into_iter().chain(referrer) {
            self.add_referrer(&path, source);
        }
    }

    /// Remember a referring source when later components of its protected
    /// spelling can recur in this dependency's metadata. A trailing filename
    /// can be ordinary in unrelated declarations.
    pub fn add_referrer(&mut self, path: &Path, origin: &Arc<DirectoryOrigin>) {
        if !self.has_scoped_components(origin) {
            return;
        }
        let path = uv_fs::normalize_path(path);
        if let Some(previous) = self.0.referrers.get(path.as_ref())
            && previous.mask.covers(&origin.mask)
        {
            return;
        }
        if origin.mask.matches(&path)
            && let Some(location) = origin
                .mask
                .additional_location(&path, self.find(&path).as_ref())
        {
            self.register(&path, &location, LocationKind::Dependency);
        }
        Arc::make_mut(&mut self.0)
            .referrers
            .entry(path.into_owned())
            .and_modify(|current| Arc::make_mut(current).extend_mask(&origin.mask))
            .or_insert_with(|| origin.clone());
    }

    /// Private components to consider when reading this source's dependencies.
    pub fn referrer(&self, path: &Path) -> Option<Arc<DirectoryOrigin>> {
        self.0
            .referrers
            .get(uv_fs::normalize_path(path).as_ref())
            .cloned()
    }

    /// A protected component can recur after several ordinary dependencies.
    fn index_names(&mut self, origin: &DirectoryOrigin, kind: LocationKind) {
        for name in &origin.mask.declared_names {
            let mut visible = origin
                .mask
                .components
                .get(name)
                .copied()
                .unwrap_or_default();
            // A saved location can mask a repeated filename in full, even when the
            // declaring URL shows the part before its query. Keep the stricter mask
            // on the location and its dependencies instead of assigning it to every
            // occurrence of the name. Earlier question marks in the decoded filename
            // could have been literal `%3F` escapes.
            if kind == LocationKind::Recorded
                && visible.is_none()
                && let Some((prefix, _)) = name.to_str().and_then(|name| name.rsplit_once('?'))
            {
                visible = Some(prefix.len());
            }
            if !self.0.declared_names.covers_name(name, visible) {
                Arc::make_mut(&mut self.0)
                    .declared_names
                    .components
                    .insert(name.clone(), visible);
            }
        }
    }

    /// Prefer an exact location over a shared prefix and an explicit member over a dependency.
    fn register(&mut self, path: &Path, origin: &Arc<DirectoryOrigin>, kind: LocationKind) {
        let mut location = DirectoryLocation {
            declaration: origin.clone(),
            protected: origin.clone(),
            kind,
        };
        if let Some(previous) = self.0.paths.get(path) {
            if previous.priority(path) <= location.priority(path) {
                let protected = previous.protected.with_mask(&origin.mask);
                if Arc::ptr_eq(&protected, &previous.protected) {
                    return;
                }
                location = previous.clone();
                location.protected = protected;
            } else {
                location.protected = origin.with_mask(&previous.protected.mask);
            }
        }
        Arc::make_mut(&mut self.0)
            .paths
            .insert(path.to_owned(), location);
    }

    /// Components after a slash in a query can also be ordinary filenames.
    /// Their protection applies to the member and its dependencies.
    pub fn member_with_scoped_components(&self, path: &Path) -> Option<&Arc<DirectoryOrigin>> {
        let location = self.0.paths.get(path)?;
        (location.kind != LocationKind::Dependency
            && self.has_scoped_components(&location.protected))
        .then_some(&location.protected)
    }

    fn has_scoped_components(&self, origin: &DirectoryOrigin) -> bool {
        !self.0.declared_names.covers(&origin.mask)
    }

    /// Select a declaration when the filename itself needs protection.
    /// Separate requirements of the same file can specify different hashes.
    pub fn find_repeated(&self, path: &Path) -> Option<Arc<DirectoryOrigin>> {
        let path = uv_fs::normalize_path(path);
        let origin = self.find(&path)?;
        origin.mask.matches(&path).then_some(origin)
    }

    /// Use the closest declaration to identify the path. An enclosing declaration
    /// can conceal additional components that recur below the selected location.
    pub fn find(&self, path: &Path) -> Option<Arc<DirectoryOrigin>> {
        let path = uv_fs::normalize_path(path);
        let nearest = path
            .ancestors()
            .filter_map(|path| {
                self.0
                    .paths
                    .get(path)
                    .map(|location| (location.kind, location.protected.clone()))
            })
            .reduce(|(kind, nearest), (parent_kind, enclosing)| {
                if kind == LocationKind::Recorded && parent_kind != LocationKind::Recorded {
                    (parent_kind, enclosing.with_mask(&nearest.mask))
                } else {
                    (kind, nearest.with_mask(&enclosing.mask))
                }
            })
            .map(|(_, location)| location);

        self.0
            .declared_names
            .additional_location(&path, nearest.as_ref())
            .or(nearest)
    }
}

impl Debug for DirectoryOrigins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectoryOrigins")
            .field("len", &self.0.paths.len())
            .finish_non_exhaustive()
    }
}

/// A protected directory declaration and the filesystem location it identifies.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd, Hash)]
pub struct DirectoryOrigin {
    /// Whether an enclosing distribution error identifies the declaration.
    named: bool,
    directory: PathBuf,
    mask: DirectoryMask,
    declaration: String,
}

impl Debug for DirectoryOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Debug::fmt(&self.declaration, f)
    }
}

impl DirectoryOrigin {
    /// Paths known to inherit the protected directory declaration or one of
    /// its concealed components.
    fn scopes<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a Path> {
        std::iter::once(self.directory.as_path())
            .chain(self.mask.prefix.as_deref())
            .chain(self.repeated_prefix(path))
    }

    /// Whether two readers identify the same directory by the same label.
    /// Additional components to conceal in outgoing dependencies are retained
    /// by the reader lowering the manifest.
    pub fn same_label(&self, other: &Self) -> bool {
        self.directory == other.directory
            && self.named == other.named
            && self.declaration == other.declaration
    }

    /// A named distribution identifies the directory in the enclosing error.
    /// Use paths relative to the declaration for files in that error.
    pub fn with_named_distribution(mut self: Arc<Self>, named: bool) -> Arc<Self> {
        if self.named != named {
            Arc::make_mut(&mut self).named = named;
        }
        self
    }

    /// Choose the closest declaration for a path while concealing components
    /// identified by either declaration. A dependency of one member can be
    /// located inside another member's directory.
    pub fn closest_for(self: &Arc<Self>, path: &Path, member: &Arc<Self>) -> Arc<Self> {
        if self.preferred_for(path, member) {
            self.with_mask(&member.mask)
        } else {
            member.with_mask(&self.mask)
        }
    }

    fn with_mask(self: &Arc<Self>, mask: &DirectoryMask) -> Arc<Self> {
        let covered = self.mask.covers(mask);
        let overlap = self.overlaps_declaration(mask);
        if covered && !overlap {
            return self.clone();
        }
        let mut origin = self.as_ref().clone();
        if overlap {
            origin.declaration = mask.apply(origin.declaration, None);
        }
        if !covered {
            origin.extend_mask(mask);
        }
        Arc::new(origin)
    }

    fn extend_mask(&mut self, mask: &DirectoryMask) {
        let additional = DirectoryMask {
            components: self.mask.additions(mask).collect(),
            ..DirectoryMask::default()
        };
        self.declaration = additional.apply(
            std::mem::take(&mut self.declaration),
            Some(MaskSource::Masked(&self.mask)),
        );
        self.mask.components.extend(additional.components);
    }

    /// A component hidden only inside a query can still be visible in the
    /// path. A different declaration can conceal that same name independently.
    fn overlaps_declaration(&self, mask: &DirectoryMask) -> bool {
        self.mask.prefix != mask.prefix
            && self
                .declaration
                .split_once(['?', '#'])
                .is_some_and(|(path, _)| {
                    path.split(std::path::is_separator)
                        .any(|part| mask.concealed_part(part).is_some())
                })
    }

    /// Whether this declaration identifies more of the path than a registered member.
    /// For the same directory, retain the context of the enclosing distribution.
    fn preferred_for(&self, path: &Path, member: &Self) -> bool {
        if self.directory == member.directory {
            return true;
        }
        let path = uv_fs::normalize_path(path);
        self.shared_depth(&path) > member.shared_depth(&path)
    }

    fn shared_depth(&self, path: &Path) -> usize {
        path.components()
            .zip(self.directory.components())
            .take_while(|(a, b)| a == b)
            .count()
    }

    /// A dependency can repeat a concealed component in a different part
    /// of the tree. Scope its inherited declaration to that component so
    /// ordinary neighboring paths retain their own locations.
    fn repeated_prefix<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let mut names = path.iter().skip(self.shared_depth(path));
        names.find(|name| self.mask.concealed_part(&name.to_string_lossy()).is_some())?;
        path.ancestors().nth(names.count())
    }

    /// Use a path relative to the declaration within its directory. Elsewhere,
    /// a dependency can repeat a protected component but has its own location.
    pub fn location_for(self: &Arc<Self>, path: &Path) -> Option<Arc<Self>> {
        if uv_fs::normalize_path(path).starts_with(&self.directory) {
            Some(self.clone())
        } else {
            self.mask.repeated_in(path, None).location(path)
        }
    }

    /// Identify the file in a diagnostic for this source.
    pub fn file_label(&self, path: &Path) -> String {
        if self.named
            && let Some(relative) = self.relative_label(path)
        {
            if relative.is_empty() {
                return ".".into();
            }
            return relative.escape_debug().to_string();
        }
        self.label(path).escape_debug().to_string()
    }

    /// Show an authored path or glob verbatim when the original reference is visible
    /// in its path relative to the protected directory. Generated workspace entries
    /// can include the sensitive directory components that this relative path omits.
    pub fn reference_label(&self, base: &Path, reference: &str) -> String {
        let path = base.join(reference);
        if let Ok(relative) = uv_fs::relative_to(&path, &self.directory)
            && has_reference_suffix(&relative, reference)
        {
            self.mask.apply(reference.to_owned(), None)
        } else {
            self.file_label(&path)
        }
    }

    /// Display a path with its source declaration if it has one.
    pub fn label_or<'a>(
        origin: Option<impl std::borrow::Borrow<Self> + 'a>,
        path: &'a Path,
        fallback: impl Display + 'a,
    ) -> impl Display + 'a {
        std::fmt::from_fn(move |f| match &origin {
            Some(origin) => write!(f, "{}", origin.borrow().label(path).escape_debug()),
            None => Display::fmt(&fallback, f),
        })
    }

    fn relative_label(&self, path: &Path) -> Option<String> {
        use uv_fs::Simplified;
        let path = uv_fs::relative_to(path, &self.directory).ok()?;
        Some(self.mask.apply(path.portable_display().to_string(), None))
    }

    /// Describe a file using its path from the declared directory.
    pub fn label(&self, path: &Path) -> String {
        if let Some(relative) = self.relative_label(path)
            && !relative.is_empty()
        {
            format!("{relative} for {}", self.declaration)
        } else {
            self.declaration.clone()
        }
    }
}

/// A relative reference can spell the visible suffix of a location with an explicit `./`.
fn has_reference_suffix(path: &Path, reference: &str) -> bool {
    let suffix = Path::new(reference);
    path.ends_with(suffix.strip_prefix(".").unwrap_or(suffix))
}

/// Components concealed by the declaration of a local directory.
#[derive(Clone, Default, Eq, Ord, PartialEq, PartialOrd, Hash)]
struct DirectoryMask {
    /// The first protected component in the directory determines its scope for siblings.
    prefix: Option<PathBuf>,
    /// Names with a corresponding masked component in the source declaration.
    /// An authority and a query can identify separate protected components.
    declared_names: Vec<OsString>,
    /// The visible prefix of each filename. A fully concealed component has
    /// no prefix. A masked username with a visible host has an empty prefix.
    components: BTreeMap<OsString, Option<usize>>,
}

/// Match a label against its declaration, a prior mask, or the resolved path.
#[derive(Clone, Copy)]
enum MaskSource<'a> {
    Spelling(&'a str),
    Masked(&'a DirectoryMask),
    Resolved {
        path: &'a str,
        filename: Option<&'a str>,
    },
}

impl DirectoryMask {
    fn covers_name(&self, name: &OsStr, visible: Option<usize>) -> bool {
        self.components
            .get(name)
            .is_some_and(|&prefix| prefix <= visible)
    }

    fn covers(&self, other: &Self) -> bool {
        other
            .components
            .iter()
            .all(|(name, &visible)| self.covers_name(name, visible))
    }

    fn additions<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl Iterator<Item = (OsString, Option<usize>)> + 'a {
        other
            .components
            .iter()
            .filter(|(name, visible)| !self.covers_name(name, **visible))
            .map(|(name, &visible)| (name.clone(), visible))
    }

    fn insert(&mut self, name: &OsStr, visible: Option<usize>) {
        if !self.covers_name(name, visible) {
            self.components.insert(name.to_owned(), visible);
        }
    }

    /// Extend the closest location when another declaration conceals a component
    /// of this filename. A repeated component can also identify its own location.
    fn additional_location(
        &self,
        path: &Path,
        nearest: Option<&Arc<DirectoryOrigin>>,
    ) -> Option<Arc<DirectoryOrigin>> {
        let repeated = self.repeated_in(path, nearest.map(AsRef::as_ref));
        if repeated.components.is_empty() {
            None
        } else if let Some(origin) = nearest {
            Some(origin.with_mask(&repeated))
        } else {
            repeated.location(path)
        }
    }

    /// Only the resolved path and the masked spelling survive a cache read.
    /// Parse the spelling at the filesystem root since its original working
    /// directory and variable values can be unknown. A component can occur
    /// more than once, including in both a visible segment and a credential.
    fn from_cached_label(directory: &Path, label: &str) -> Self {
        let parse = |source: &str| {
            VerbatimUrl::parse_expanded_url(source, directory.ancestors().last())
                .ok()?
                .to_file_path()
                .ok()
        };
        let path = parse(label).unwrap_or_default();
        // An escaped question mark is part of the filename. Identify the
        // query delimiter in the spelling that was saved, before decoding it.
        let shortened = label.split_once('?').and_then(|(path, _)| parse(path));
        let last_prefix = shortened
            .as_deref()
            .unwrap_or(&path)
            .file_name()
            .and_then(OsStr::to_str);
        let authority = label
            .strip_prefix("file://")
            .and_then(|url| url.split(['/', '?', '#']).next())
            .filter(|part| part.contains('*') && part.contains('@'))
            .map(normalize_url_path);
        let visible = path.iter().counts();
        let mut mask = Self::default();
        for (name, count) in directory.iter().counts() {
            if visible.get(name).copied().unwrap_or_default() < count {
                let prefix = last_prefix.filter(|prefix| {
                    name.to_str()
                        .and_then(|name| name.strip_prefix(prefix))
                        .is_some_and(|suffix| suffix.starts_with('?'))
                });
                let prefix = prefix.map(str::len).or_else(|| {
                    let authority = authority.as_deref()?;
                    if !Self::matches_mask(name.to_str()?, authority) {
                        return None;
                    }
                    Self::visible_prefix(name, OsStr::new(authority))
                });
                mask.insert(name, prefix);
            }
        }
        mask
    }

    fn from_declaration(directory: &Path, source: &str, masked: &str) -> Option<Self> {
        // A source entry can be a literal filesystem path containing URL syntax.
        let literal = uv_fs::normalize_path(Path::new(source));
        let protected = uv_fs::normalize_path(Path::new(masked));
        if let Some(mask) = Self::from_paths(directory, &literal, &protected) {
            return Some(mask);
        }
        // Resolve both spellings against the same base, then match the changed
        // suffix to the actual directory. The input can be relative to a manifest.
        let path = |source: &str| {
            VerbatimUrl::parse_expanded_url(source, Some(directory))
                .ok()?
                .to_file_path()
                .ok()
        };
        Self::from_paths(directory, &path(source)?, &path(masked)?)
    }

    /// An authority can recur in the visible path of the same declaration.
    /// Names inside a concealed query do not conceal their visible counterparts.
    fn protect_declaration(&self, source: &str, masked: String) -> String {
        if let Some((path, _)) = source.split_once(['?', '#']) {
            if masked.starts_with(path) {
                return masked;
            }
            if let Some(name) = self.prefix.as_deref().and_then(Path::file_name) {
                let mut authority = Self::default();
                authority.insert(name, self.components.get(name).copied().unwrap_or_default());
                return authority.apply(masked, None);
            }
        }
        self.apply(masked, None)
    }

    fn from_paths(directory: &Path, source: &Path, masked: &Path) -> Option<Self> {
        let mut actual = source.components();
        let mut visible = masked.components();
        let (first, replacement) = actual.find_map(|part| {
            let replacement = visible.next();
            (Some(part) != replacement).then_some((part, replacement))
        })?;
        let prefix = directory.ancestors().nth(actual.clone().count())?;
        if prefix.file_name()? != first.as_os_str() || !directory.ends_with(actual.as_path()) {
            return None;
        }
        let mut mask = Self {
            prefix: Some(prefix.to_owned()),
            ..Self::default()
        };
        let remaining = actual.map(|part| (part, visible.next()));
        for (component, replacement) in std::iter::once((first, replacement)).chain(remaining) {
            if replacement == Some(component) {
                continue;
            }
            let name = component.as_os_str();
            if mask.declared_names.is_empty() || replacement.is_some() {
                mask.declared_names.push(name.to_owned());
            }
            // A masked query can consume separators and trailing filenames.
            // Keep those components in the scope of this declaration.
            let visible = replacement.and_then(|part| Self::visible_prefix(name, part.as_os_str()));
            mask.insert(name, visible);
        }
        Some(mask)
    }

    fn visible_prefix(name: &OsStr, displayed: &OsStr) -> Option<usize> {
        let bytes = displayed.as_encoded_bytes();
        let common = name
            .as_encoded_bytes()
            .iter()
            .zip(bytes)
            .take_while(|(a, b)| a == b)
            .count();
        // A concealed query can erase a parent traversal. An unrelated replacement
        // may begin with the same letters without revealing any of this filename.
        if bytes.get(common).is_some_and(|&byte| byte != b'*') {
            return None;
        }
        (common > 0 || (bytes.starts_with(b"*") && bytes.contains(&b'@'))).then_some(common)
    }

    /// Mask a repeated component in a declaration or derived path. The original
    /// component can be literal in a local path and percent-encoded in a file URL.
    fn apply(&self, label: String, original: Option<MaskSource<'_>>) -> String {
        let original = original.filter(|_| label.starts_with("file:"));
        match uv_redacted::mask_ranges(&label, &self.ranges(&label, original)) {
            Cow::Borrowed(_) => label,
            Cow::Owned(protected) => protected,
        }
    }

    fn ranges(&self, label: &str, original: Option<MaskSource<'_>>) -> Vec<std::ops::Range<usize>> {
        if self.components.is_empty() {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        let mut start = 0;
        let mut names = match original {
            Some(MaskSource::Spelling(path) | MaskSource::Resolved { path, .. }) => {
                Some(path.split(std::path::is_separator))
            }
            Some(MaskSource::Masked(_)) | None => None,
        };
        for segment in label.split(std::path::is_separator) {
            let name = names.as_mut().and_then(Iterator::next);
            let end = start + segment.len();
            let last = end == label.len();
            let concealed = match original {
                Some(MaskSource::Resolved { path, filename }) => {
                    // A traversal in the query can remove its shortened filename
                    // from this position in the resolved path.
                    let hidden = if !last {
                        name.is_some_and(|name| self.conceals_original(name, segment))
                    } else if let Some(name) =
                        filename.or_else(|| name.filter(|name| Self::matches_mask(name, segment)))
                    {
                        self.conceals_original(name, segment)
                    } else {
                        // A saved reference omits the query. If the two paths
                        // diverge, check the filenames still present in the path.
                        path.split(std::path::is_separator)
                            .any(|name| self.conceals_original(name, segment))
                    };
                    hidden.then_some(0..segment.len())
                }
                Some(MaskSource::Spelling(_)) => name.and_then(|name| {
                    let name = if start == 0 {
                        name.strip_prefix("file:").unwrap_or(name)
                    } else {
                        name
                    };
                    Self::concealed_url_part(segment, start == 0, |shown| {
                        normalize_url_path(name)
                            .split(std::path::is_separator)
                            .zip(shown.split(std::path::is_separator))
                            .any(|(name, shown)| self.conceals_original(name, shown))
                    })
                }),
                Some(MaskSource::Masked(previous)) if last || segment.contains(['?', '*']) => {
                    // A saved spelling may omit the whole query. Consider only
                    // names that were already concealed in that spelling.
                    Self::concealed_url_part(segment, start == 0, |shown| {
                        let filename = shown
                            .rsplit(std::path::is_separator)
                            .next()
                            .unwrap_or_default();
                        previous.components.keys().any(|name| {
                            name.to_str()
                                .is_some_and(|name| self.conceals_original(name, filename))
                        })
                    })
                }
                Some(MaskSource::Masked(_)) | None => None,
            };
            if let Some(range) = concealed.or_else(|| self.concealed_part(segment)) {
                ranges.push(start + range.start..start + range.end);
            }
            start = end + 1;
        }
        ranges
    }

    /// Match a decoded URL component while masking only its visible spelling.
    /// An escaped question mark belongs to the filename.
    fn concealed_url_part(
        segment: &str,
        first: bool,
        hidden: impl FnOnce(&str) -> bool,
    ) -> Option<std::ops::Range<usize>> {
        let value = if first {
            segment.strip_prefix("file:").unwrap_or(segment)
        } else {
            segment
        };
        let shown = value.split_once(['?', '#']).map_or(value, |(path, _)| path);
        let offset = segment.len() - value.len();
        hidden(&normalize_url_path(shown)).then_some(offset..offset + shown.len())
    }

    /// Match the physical filename when the displayed component already has
    /// a byte mask or omits the query suffix concealed by a child's declaration.
    fn conceals_original(&self, name: &str, displayed: &str) -> bool {
        if name == displayed
            || self.components.get(OsStr::new(name)).is_none_or(|&prefix| {
                Self::visible_prefix(OsStr::new(name), OsStr::new(displayed)) <= prefix
            })
        {
            return false;
        }
        Self::matches_mask(name, displayed)
    }

    /// Whether this spelling can result from masking or shortening the filename.
    fn matches_mask(name: &str, displayed: &str) -> bool {
        if let Some((prefix, suffix)) = displayed.split_once('*') {
            // Each concealed percent escape accounts for two additional asterisks.
            let suffix = suffix.trim_start_matches('*');
            let width = displayed.len() - prefix.len() - suffix.len();
            // The visible suffix of a masked authority can recur in the omitted query.
            if let Some(name) = name.strip_prefix(prefix)
                && name.match_indices(suffix).any(|(len, _)| {
                    let tail = &name[len + suffix.len()..];
                    (tail.is_empty() || tail.starts_with('?'))
                        && width > len
                        && width <= 3 * len
                        && (width - len).is_multiple_of(2)
                })
            {
                return true;
            }
        }
        name.get(displayed.len()..)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('?'))
            && name
                .bytes()
                .zip(displayed.bytes())
                .all(|(original, shown)| original == shown || shown == b'*')
    }

    /// Select concealed names from declarations outside this directory.
    fn repeated_in(&self, path: &Path, nearest: Option<&DirectoryOrigin>) -> Self {
        let mut repeated = Self::default();
        if self.components.is_empty() {
            return repeated;
        }
        for name in path {
            let visible = self.components.get(name).copied().unwrap_or_default();
            if !nearest.is_some_and(|origin| origin.mask.covers_name(name, visible))
                && self.contains(name)
            {
                repeated.insert(name, visible);
            }
        }
        repeated
    }

    /// Identify a local dependency by its own URL when it falls outside the
    /// declaring directory but repeats a protected component.
    fn location(self, path: &Path) -> Option<Arc<DirectoryOrigin>> {
        if self.components.is_empty() {
            return None;
        }
        let url = SafeUrl::from_file_path(path).ok()?;
        let declaration = self.apply(url.as_str().to_owned(), None);
        Some(Arc::new(DirectoryOrigin {
            named: false,
            directory: path.to_owned(),
            mask: self,
            declaration,
        }))
    }

    fn matches(&self, path: &Path) -> bool {
        path.iter().any(|name| self.contains(name))
    }

    fn contains(&self, name: &OsStr) -> bool {
        self.components.contains_key(name)
            || name.to_str().is_some_and(|segment| {
                segment.contains(['%', '?', '#']) && self.concealed_part(segment).is_some()
            })
    }

    fn concealed_part(&self, segment: &str) -> Option<std::ops::Range<usize>> {
        if self.components.contains_key(OsStr::new(segment)) {
            return Some(0..segment.len());
        }
        let value = segment.strip_prefix("file:").unwrap_or(segment);
        // Try the complete filename first. In a URL spelling, an unescaped
        // suffix can follow the final component. Split it before decoding.
        let path = value.split_once(['?', '#']).map(|(path, _)| path);
        for spelling in std::iter::once(value).chain(path) {
            let decoded = normalize_url_path(spelling);
            if self.components.contains_key(OsStr::new(spelling))
                || Path::new(decoded.as_ref())
                    .iter()
                    .any(|name| self.components.contains_key(name))
            {
                let start = segment.len() - value.len();
                return Some(start..start + spelling.len());
            }
        }
        None
    }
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
        let declaration = if self.directory_origin.is_some() || self.scheme() == "file" {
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
            directory_origin: None,
        }
    }

    /// Change the serialization policy while retaining the original input and path preferences.
    #[must_use]
    pub fn with_policy<Q: SerializationPolicy>(self, policy: Q) -> VerbatimUrl<Q> {
        VerbatimUrl {
            url: self.url.with_policy(policy),
            source: self.source,
            directory_origin: self.directory_origin,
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
        if matches!(input.kind, SourceKind::CachedLabel | SourceKind::LockedPath) {
            input.kind = SourceKind::Declaration;
        }
        self
    }

    /// Use the lockfile's path when exporting a requirement. A saved location
    /// identifies the same file in diagnostics.
    #[must_use]
    pub fn with_locked_path(mut self, path: &str) -> Self {
        let input = self.source.input_mut();
        input.text = Some(ArcStr::from(path));
        input.kind = SourceKind::LockedPath;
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
            SourceKind::Declaration | SourceKind::Expanded | SourceKind::LockedPath => {
                self.source.input().text.as_deref()
            }
            SourceKind::CachedLabel => Some(self.url.as_str()),
        }
    }

    /// Return the sanitized location relative to the resolved path for storage.
    pub fn file_url_reference(&self) -> Option<String> {
        match &self.source {
            Source::Protected(source) => {
                if let Some(origin) = self.directory_origin.as_ref()
                    && let Some(masked) = self.protect_location(
                        Some(&origin.mask),
                        &self.resolve_file_url(&source.file_url),
                    )
                {
                    return Some(masked.relative_to(&self.url));
                }
                Some(source.file_url.clone())
            }
            Source::Plain(_) => self
                .file_url_for_report()
                .map(|url| url.relative_to(&self.url)),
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
        self.declared_file_url().or_else(|| {
            let origin = self.directory_origin.as_ref()?;
            let path = self.url.to_file_path().ok()?;
            origin
                .scopes(&path)
                .any(|scope| path.starts_with(scope))
                .then(|| {
                    // The child's declaration can identify credentials that normalization
                    // obscures. Its mask also contains the inherited components.
                    let declared = self.declared_directory_origin();
                    let mask = &declared.as_ref().unwrap_or(origin).mask;
                    self.protect_location(Some(mask), &self.url.to_report_url())
                        .unwrap_or_else(Self::unknown_location)
                })
        })
    }

    fn declared_file_url(&self) -> Option<ReportUrl> {
        let Source::Protected(source) = &self.source else {
            return None;
        };
        let location = self.resolve_file_url(&source.file_url);
        let mask = self.directory_origin.as_ref().map(|origin| &origin.mask);
        Some(self.protect_location(mask, &location).unwrap_or(location))
    }

    /// Mask directory components and nested URL credentials using the same
    /// decoded filename. A concealed component may itself identify a scheme.
    fn protect_location(
        &self,
        mask: Option<&DirectoryMask>,
        location: &ReportUrl,
    ) -> Option<ReportUrl> {
        let path = location.as_url().to_file_path().ok()?;
        let path = path.to_string_lossy();
        let ranges = mask.map_or_else(Vec::new, |mask| {
            // A query can traverse back to the same path while concealing a longer name.
            let filename = self.declared_filename(&path);
            if filename.is_none() && self.url.path() == location.as_url().path() {
                return mask.ranges(&path, None);
            }
            let original = self.url.to_file_path().ok();
            let original = original.as_ref().map(|path| path.to_string_lossy());
            let source = original.as_deref().map(|path| MaskSource::Resolved {
                path,
                filename: filename.as_deref(),
            });
            mask.ranges(&path, source)
        });
        let Cow::Owned(masked) = uv_redacted::redact_url_value_with_ranges(&path, ranges) else {
            return None;
        };
        Some(
            SafeUrl::from_file_path(masked)
                .map_or_else(|()| Self::unknown_location(), SafeUrl::into_report_url),
        )
    }

    /// Recover the unshortened filename from the declaration. A traversal
    /// inside its query can remove that component from the operational path.
    fn declared_filename(&self, location: &str) -> Option<String> {
        let input = self.source.input();
        let text = input.text.as_deref()?;
        let spelling = match input.kind {
            SourceKind::Declaration => Cow::Borrowed(text),
            SourceKind::Expanded => expand_env_vars(text),
            SourceKind::CachedLabel | SourceKind::LockedPath => return None,
        };
        let (scheme, source) = split_scheme(&spelling)?;
        if !scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let (path, query) = source.split_once('?')?;
        let name = normalize_url_path(path.rsplit(std::path::is_separator).next()?);
        let name = name.rsplit(std::path::is_separator).next()?;
        if name != location.rsplit(std::path::is_separator).next()? {
            return None;
        }
        let query = normalize_url_path(query.split(['/', '#']).next()?);
        let query = query.split(std::path::is_separator).next()?;
        Some(format!("{name}?{query}"))
    }

    fn resolve_file_url(&self, reference: &str) -> ReportUrl {
        self.url
            .join(reference)
            .ok()
            .filter(|url| url.scheme() == "file")
            .map_or_else(Self::unknown_location, SafeUrl::into_report_url)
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

    /// The protected declaration to use when naming files in this local directory.
    pub fn directory_origin(&self) -> Option<Arc<DirectoryOrigin>> {
        self.declared_directory_origin()
            .or_else(|| self.directory_origin.clone())
    }

    /// The protected location supplied by this directory's own declaration.
    fn declared_directory_origin(&self) -> Option<Arc<DirectoryOrigin>> {
        let mut location = None;
        let declaration = self.redact_declaration(|source| {
            let masked = crate::masked_source_url(source)?;
            let directory = self.url.to_file_path().ok()?;
            let mask =
                DirectoryMask::from_declaration(&directory, source, &masked).unwrap_or_default();
            let declaration = mask.protect_declaration(source, masked);
            location = Some((directory, mask));
            Some(declaration)
        })?;
        // Cached labels already have a masked spelling and bypass the callback.
        let (directory, mut mask) = if let Some(location) = location {
            location
        } else {
            let directory = self.url.to_file_path().ok()?;
            // A saved file reference is relative to the operational URL. Comparing the two
            // resolved paths identifies the protected prefix shared by a workspace root
            // and its members. Cached input labels can have an unknown working directory.
            let mask = self
                .declared_file_url()
                .filter(|_| {
                    self.source.input().kind != SourceKind::CachedLabel
                        && declaration != HIDDEN_FILE_URL
                })
                .and_then(|location| location.into_url().to_file_path().ok())
                .and_then(|path| DirectoryMask::from_paths(&directory, &directory, &path))
                .unwrap_or_else(|| DirectoryMask::from_cached_label(&directory, &declaration));
            (directory, mask)
        };
        if let Some(origin) = &self.directory_origin {
            for (name, &visible) in &origin.mask.components {
                mask.insert(name, visible);
            }
        }
        Some(Arc::new(DirectoryOrigin {
            named: false,
            directory,
            mask,
            declaration,
        }))
    }

    /// Associate this dependency with the protected directory that declared it.
    pub fn inherit_directory_origin(&mut self, origin: &Arc<DirectoryOrigin>) {
        self.directory_origin = Some(match &self.directory_origin {
            Some(current) => origin.with_mask(&current.mask),
            None => origin.clone(),
        });
    }

    fn redact_source(&self, redact: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        // Two declarations can resolve to the same file and conceal different
        // fields. A relative declaration can shorten a protected filename
        // when its entire suffix is already visible there.
        let label = self.redact_declaration(redact);
        if let Some(origin) = &self.directory_origin
            && let Ok(path) = self.url.to_file_path()
            && label.as_ref().is_none_or(|label| {
                path == origin.directory
                    && has_reference_suffix(Path::new(label), &origin.declaration)
            })
        {
            return Some(origin.label(&path));
        }
        label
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

    fn redact_declaration(&self, redact: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        let redact = |input: &str| {
            let masked = redact(input)?;
            Some(match &self.directory_origin {
                Some(origin) => origin.mask.apply(masked, Some(MaskSource::Spelling(input))),
                None => masked,
            })
        };
        self.source
            .input()
            .text
            .as_deref()
            .and_then(|source| match self.source.input().kind {
                SourceKind::LockedPath
                    if self.directory_origin.is_none()
                        && matches!(self.source, Source::Protected(_)) =>
                {
                    None
                }
                SourceKind::Declaration | SourceKind::LockedPath => redact(source),
                SourceKind::Expanded => redact_expanded_source(source, redact),
                SourceKind::CachedLabel => {
                    if let Some(origin) = &self.directory_origin
                        && let Ok(directory) = self.url.to_file_path()
                    {
                        let previous = DirectoryMask::from_cached_label(&directory, source);
                        Some(
                            origin
                                .mask
                                .apply(source.to_owned(), Some(MaskSource::Masked(&previous))),
                        )
                    } else {
                        Some(source.to_owned())
                    }
                }
            })
            .or_else(|| {
                self.declared_file_url()
                    .filter(|_| self.directory_origin.is_none())
                    .map(|url| url.to_string())
            })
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

impl VerbatimUrl {
    /// Parse an already expanded PEP 508 URL.
    #[cfg_attr(not(feature = "non-pep508-extensions"), allow(unused_variables))]
    fn parse_expanded_url(
        expanded: &str,
        working_dir: Option<&Path>,
    ) -> Result<Self, VerbatimUrlError> {
        #[cfg(feature = "non-pep508-extensions")]
        let path_error = |error| crate::redact_url_error::<Self>(error, expanded, true);

        let scheme = split_scheme(expanded)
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
            Some(_) => Self::parse_url(expanded)?,
            #[cfg(feature = "non-pep508-extensions")]
            None => Self::from_path_with_fragment(expanded, working_dir).map_err(path_error)?,
            #[cfg(not(feature = "non-pep508-extensions"))]
            None => return Err(VerbatimUrlError::NotAUrl(expanded.to_string())),
        };
        Ok(parsed)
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
    fn parse_url(url: &str, working_dir: Option<&Path>) -> Result<Self, Self::Err> {
        // Expand environment variables in the URL.
        let expanded = expand_env_vars(url);

        let parsed = Self::parse_expanded_url(&expanded, working_dir)?;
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
    label: Option<ArcStr>,
}

impl RejectedPath {
    /// Display the rejected path using the original directory declaration when available.
    pub fn with_origin(path: impl Into<PathBuf>, origin: Option<&DirectoryOrigin>) -> Self {
        let mut rejected = Self::from(path);
        if let Some(origin) = origin {
            rejected.set_redacted_label(origin.file_label(rejected.as_ref()));
        }
        rejected
    }

    fn display<'a>(&'a self, fallback: impl Display + 'a) -> impl Display + 'a {
        std::fmt::from_fn(move |f| match self.label.as_deref() {
            Some(label) => f.write_str(label),
            None => Display::fmt(&fallback, f),
        })
    }

    /// Display the declared label or the path relative to the working directory.
    pub fn user_display(&self) -> impl Display + '_ {
        use uv_fs::Simplified;
        self.display(self.path.user_display())
    }

    /// Display the declared label or the simplified filesystem path.
    pub fn simplified_display(&self) -> impl Display + '_ {
        use uv_fs::Simplified;
        self.display(self.path.simplified_display())
    }

    /// Display the supplied redacted label while retaining the checked path.
    pub fn set_redacted_label(&mut self, label: String) {
        self.label = Some(label.into());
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
    fn repeated_authority_before_query() {
        let source = "user@host/user@host/tree?key/tree";
        let masked = "****@host/user@host/tree?********";
        let path = Path::new(source);
        let mask = DirectoryMask::from_paths(path, path, Path::new(masked)).unwrap();
        assert_eq!(
            mask.protect_declaration(source, masked.to_owned()),
            "****@host/*********/tree?********"
        );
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

    /// The member's first query hides `private?query`. The child's own
    /// declaration can keep `private` as its final visible URL component.
    #[test]
    fn inherited_location_masks_shortened_component() -> Result<(), VerbatimUrlError> {
        let root = std::path::absolute("tree/private?query").unwrap();
        let member = VerbatimUrl::from_absolute_path(root.join("member"))?
            .with_given("file:./unused?key=value/../tree/private?query/member");
        let origin = member.directory_origin().unwrap();
        let leaf = VerbatimUrl::from_absolute_path(root.join("leaf"))?;
        for reference in ["../private", "../../****/private", "../pri****"] {
            let mut source = leaf
                .clone()
                .with_file_url_reference(Some(reference.to_owned()));
            source.inherit_directory_origin(&origin);
            assert_eq!(
                source.file_url_reference().as_deref(),
                Some("../../****/*******")
            );
        }
        let mut declared = leaf.with_given("file:./tree/private?query/leaf");
        declared.inherit_directory_origin(&origin);
        assert_eq!(declared.to_string(), "file:./****/*******");
        assert_eq!(
            declared.redacted_source_url().as_deref(),
            Some("file:./****/*******?**********")
        );

        // Another filename sharing the same visible prefix is not concealed.
        let mut other = VerbatimUrl::from_absolute_path(
            std::path::absolute("tree/private?other/leaf").unwrap(),
        )?
        .with_given("file:./tree/private?other/leaf");
        other.inherit_directory_origin(&origin);
        assert_eq!(other.to_string(), "file:./****/private");
        Ok(())
    }

    /// A traversal inside the query removes the last component of the report
    /// location from the resolved path.
    #[cfg(feature = "non-pep508-extensions")]
    #[test]
    fn inherited_location_after_parent_traversal() -> Result<(), VerbatimUrlError> {
        let cwd = std::env::current_dir().unwrap();
        let member: VerbatimUrl = Pep508Url::parse_url(
            "file:./unused?key=value/../tree/private?query/member",
            Some(&cwd),
        )?;
        let origin = member.directory_origin().unwrap();
        let mut child: VerbatimUrl = Pep508Url::parse_url(
            "file:./private?query/../tree/private?query/leaf",
            Some(&cwd),
        )?;
        child.inherit_directory_origin(&origin);
        let mut recorded = VerbatimUrl::from_url(child.to_url())
            .with_file_url_reference(Some("../../private".to_owned()));
        recorded.inherit_directory_origin(&origin);
        for url in [&child, &recorded] {
            assert_eq!(url.file_url_reference().as_deref(), Some("../../*******"));
            assert_eq!(
                url.to_report_url().as_url().to_file_path().unwrap(),
                cwd.join("*******")
            );
        }

        let mut other: VerbatimUrl = Pep508Url::parse_url(
            "file:./private?other/../tree/private?query/leaf",
            Some(&cwd),
        )?;
        other.inherit_directory_origin(&origin);
        assert_eq!(other.raw(), child.raw());
        assert_eq!(other.file_url_reference().as_deref(), Some("../../private"));
        Ok(())
    }

    /// The query-free location and the resolved path can coincide after traversal.
    #[cfg(feature = "non-pep508-extensions")]
    #[test]
    fn inherited_location_after_returning_to_shortened_filename() -> Result<(), VerbatimUrlError> {
        let cwd = std::env::current_dir().unwrap();
        let member: VerbatimUrl = Pep508Url::parse_url(
            "file:./unused?key=value/../tree/private?query/member",
            Some(&cwd),
        )?;
        let origin = member.directory_origin().unwrap();
        for (spelling, expected) in [
            ("file:./tree/private?query/../private", "../****/*******"),
            ("file:./tree/private?other/../private", "../****/private"),
        ] {
            let mut child: VerbatimUrl = Pep508Url::parse_url(spelling, Some(&cwd))?;
            child.inherit_directory_origin(&origin);
            assert_eq!(child.to_file_path().unwrap(), cwd.join("tree/private"));
            assert_eq!(child.file_url_reference().as_deref(), Some(expected));
        }
        Ok(())
    }

    /// A stricter member mask also applies when the child's URL hides part of the
    /// same filename. A different filename sharing a visible prefix stays visible.
    #[cfg(feature = "non-pep508-extensions")]
    #[test_case::test_case("user@host", "file://user@host/leaf",
        "file://*********/leaf"; "masked username")]
    #[test_case::test_case("user:secret@host", "file://user:secret@host/leaf",
        "file://****************/leaf"; "partial authority")]
    #[test_case::test_case("user:secret@host", "file://user:se%63ret@host/leaf",
        "file://******************/leaf"; "encoded password")]
    #[test_case::test_case("user:secret@host?key", "file://user:se%63ret@host?key/leaf",
        "file://******************"; "encoded password before a query")]
    #[test_case::test_case("tree/private?query", "file:./tree/private%3Fquery/private?other/leaf",
        "file:./****/***************/private"; "distinct shortened filename")]
    #[test_case::test_case("user:secret@host?key=@host", "file://user:se%63ret@host?key=@host/leaf",
        "file://******************"; "host repeated in query")]
    fn inherited_label_matches_declared_component(
        hidden: &str,
        spelling: &str,
        expected: &str,
    ) -> Result<(), VerbatimUrlError> {
        let cwd = std::env::current_dir().unwrap();
        let member: VerbatimUrl = Pep508Url::parse_url(
            &format!("file:./unused?key=value/../{hidden}/member"),
            Some(&cwd),
        )?;
        let origin = member.directory_origin().unwrap();
        let mut child: VerbatimUrl = Pep508Url::parse_url(spelling, Some(&cwd))?;
        let mut restored = child.clone();
        restored.restore_path_label(&child.redacted_source_url().unwrap());
        let merged = child.directory_origin().unwrap().with_mask(&origin.mask);

        child.inherit_directory_origin(&origin);
        restored.inherit_directory_origin(&origin);
        assert_eq!(child.to_string(), expected);
        assert_eq!(child.redacted_source_url().unwrap(), merged.declaration);
        assert_eq!(child.redacted_source_url(), restored.redacted_source_url());
        Ok(())
    }

    /// Restoring a masked authority leaves a visible host until another
    /// recorded origin conceals the entire filename.
    #[cfg(feature = "non-pep508-extensions")]
    #[test]
    fn recorded_child_inherits_authority_mask() -> Result<(), VerbatimUrlError> {
        let cwd = std::env::current_dir().unwrap();
        let mut child: VerbatimUrl = Pep508Url::parse_url("file://user@host/leaf", Some(&cwd))?;
        let path = child.to_file_path().unwrap();
        child.restore_path_label(&child.cached_path_label().unwrap());
        let mut origins = DirectoryOrigins::default();
        origins.insert_recorded(&path, &child.directory_origin().unwrap());
        assert_eq!(
            origins.find(&path).unwrap().label(&path),
            "file://****@host/leaf"
        );

        let member: VerbatimUrl =
            Pep508Url::parse_url("file:./unused?key=value/../user@host/member", Some(&cwd))?;
        origins.insert_recorded(
            &member.to_file_path().unwrap(),
            &member.directory_origin().unwrap(),
        );
        assert_eq!(
            origins.find(&path).unwrap().label(&path),
            "file://*********/leaf"
        );
        Ok(())
    }

    /// A recorded child can abbreviate a filename hidden by its enclosing declaration.
    #[test]
    #[cfg(feature = "non-pep508-extensions")]
    fn recorded_child_inherits_shortened_component_mask() -> Result<(), VerbatimUrlError> {
        let root = std::path::absolute("tree/key?ref?query").unwrap();
        let member = VerbatimUrl::from_absolute_path(root.join("member"))?
            .with_given("file:./unused?key=value/../tree/key%3Fref?query/member");
        let leaf = root.join("leaf");
        let child = VerbatimUrl::from_absolute_path(&leaf)?
            .with_file_url_reference(Some("../key%3Fref".to_owned()));
        let enclosing = member.directory_origin().unwrap();
        let mut origins = DirectoryOrigins::default();
        origins.insert_recorded(&leaf, &child.directory_origin().unwrap());

        // Only the enclosing source conceals the `key%3Fref` prefix.
        let other = std::path::absolute("other/key?ref?query").unwrap();
        let repeated = VerbatimUrl::from_absolute_path(&other)?
            .with_file_url_reference(Some("*************".to_owned()));
        origins.insert_recorded(&other, &repeated.directory_origin().unwrap());
        let visible =
            VerbatimUrl::from_absolute_path(std::path::absolute("tree/key?ref").unwrap())?;
        assert_eq!(origins.find(&leaf).unwrap().label(&leaf), visible.as_str());

        origins.insert_recorded(&root.join("member"), &enclosing);
        let expected =
            VerbatimUrl::from_absolute_path(std::path::absolute("****/*********").unwrap())?;
        assert_eq!(origins.find(&leaf).unwrap().label(&leaf), expected.as_str());

        let mut cached = VerbatimUrl::from_absolute_path(&leaf)?;
        cached.restore_path_label(&child.cached_path_label().unwrap());
        cached.inherit_directory_origin(&enclosing);
        assert_eq!(
            cached.redacted_source_url().as_deref(),
            Some(expected.as_str())
        );
        let mut declared =
            VerbatimUrl::from_absolute_path(&leaf)?.with_given(format!("{visible}?query/leaf"));
        declared.inherit_directory_origin(&enclosing);
        assert_eq!(
            declared.redacted_source_url(),
            Some(format!("{expected}?**********"))
        );
        Ok(())
    }

    /// A question mark in the cached URL's filename is still visible when the
    /// child's declaration conceals the query that follows it.
    #[test]
    #[cfg(feature = "non-pep508-extensions")]
    fn inherited_location_preserves_cached_encoded_question_mark() -> Result<(), VerbatimUrlError> {
        let cwd = std::env::current_dir().unwrap();
        let mut member: VerbatimUrl =
            Pep508Url::parse_url("file:./member%3Fkey?extra", Some(&cwd))?;
        member.restore_path_label(&member.cached_path_label().unwrap());
        let mut child: VerbatimUrl =
            Pep508Url::parse_url("file:./member%3Fkey?extra/leaf", Some(&cwd))?;
        child.inherit_directory_origin(&member.directory_origin().unwrap());
        assert_eq!(
            child.file_url_reference().as_deref(),
            Some("../member%3Fkey")
        );
        Ok(())
    }

    /// Encoding the first query delimiter changes which fields the declaration conceals.
    #[test]
    fn inherited_location_preserves_declared_and_cached_labels() -> Result<(), VerbatimUrlError> {
        let path = std::path::absolute("member?key?extra").unwrap();
        let source = VerbatimUrl::from_absolute_path(path)?;
        let origin = source
            .clone()
            .with_given("file:./member%3Fkey?extra")
            .directory_origin()
            .unwrap();
        let declared = source.clone().with_given("file:./member?key?extra");
        let mut cached = source;
        cached.restore_path_label(&declared.redacted_path_url().unwrap());
        for mut source in [declared, cached] {
            source.inherit_directory_origin(&origin);
            assert_eq!(
                source.redacted_path_url().as_deref(),
                Some("file:./member?*********")
            );
        }
        Ok(())
    }

    /// The parent's query conceals its whole authority. A sibling inherits the
    /// concealed `http:` component, which also identifies the sibling's password.
    #[test]
    fn stored_location_combines_overlapping_masks() -> Result<(), VerbatimUrlError> {
        let directory = std::path::absolute("member?x/http:").unwrap();
        let mut member = VerbatimUrl::from_absolute_path(directory.join("owner:one@host"))?;
        let origin = member
            .clone()
            .with_given("file:./member?x/http://owner:one@host")
            .directory_origin()
            .unwrap();
        member.inherit_directory_origin(&origin);
        let mut sibling = VerbatimUrl::from_absolute_path(directory.join("user:two@host"))?;
        sibling.inherit_directory_origin(&origin);
        assert_snapshot!(member.file_url_reference().unwrap(), @"../../********/*****/**************");
        assert_snapshot!(sibling.file_url_reference().unwrap(), @"../../********/*****/user:***@host");
        Ok(())
    }

    #[test]
    fn recorded_file_reference_identifies_protected_parent() -> Result<(), VerbatimUrlError> {
        let parent = std::path::absolute("private@host").unwrap();
        let member = parent.join("member");
        let url = VerbatimUrl::from_absolute_path(&member)?
            .with_file_url_reference(Some("../************/member".to_owned()));
        let origin = url.directory_origin().unwrap();
        let mut locations = DirectoryOrigins::default();
        locations.insert(&member, &origin);
        assert_eq!(locations.find(&parent.join("pyproject.toml")), Some(origin));
        assert!(locations.find(&parent.with_file_name("neighbor")).is_none());
        Ok(())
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
