use std::borrow::Cow;
use std::fmt;
use std::fs::Metadata;
use std::io;
use std::path::{Component, Path};

use uv_fs::Simplified;

/// The location of a cache key in a diagnostic.
pub enum CacheKeyPath<'a> {
    Path(Cow<'a, Path>),
    /// A protected declaration and the key's path relative to its source.
    Declared(Cow<'a, str>, Option<Cow<'a, Path>>),
}

impl CacheKeyPath<'_> {
    pub(crate) fn into_owned(self) -> CacheKeyPath<'static> {
        match self {
            Self::Path(path) => CacheKeyPath::Path(Cow::Owned(path.into_owned())),
            Self::Declared(declaration, relative) => CacheKeyPath::Declared(
                Cow::Owned(declaration.into_owned()),
                relative.map(|key| Cow::Owned(key.into_owned())),
            ),
        }
    }

    pub(crate) fn user_display(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(|f| match self {
            Self::Path(path) => fmt::Display::fmt(&path.user_display(), f),
            Self::Declared(..) => fmt::Display::fmt(self, f),
        })
    }
}

impl fmt::Display for CacheKeyPath<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(path) => path.display().fmt(f),
            Self::Declared(declaration, relative) => {
                if let Some(relative) = relative {
                    write!(f, "{} for ", relative.portable_display())?;
                }
                declaration.escape_debug().fmt(f)
            }
        }
    }
}

impl fmt::Debug for CacheKeyPath<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(path) => path.fmt(f),
            Self::Declared(..) => self.to_string().fmt(f),
        }
    }
}

/// A filesystem source and its optional protected declaration for cache diagnostics.
pub struct CacheSource<'a> {
    pub(crate) path: &'a Path,
    declaration: Option<String>,
}

impl<'a> CacheSource<'a> {
    pub fn new(path: &'a Path, declaration: Option<String>) -> Self {
        Self { path, declaration }
    }

    /// A key within a protected source can be identified relative to its directory.
    /// External paths can repeat a sensitive directory name, e.g. a Git worktree's metadata.
    pub(crate) fn key_path<'p>(&'p self, path: &'p Path) -> CacheKeyPath<'p> {
        if let Some(declaration) = self.declaration.as_deref() {
            let relative = path
                .strip_prefix(self.path)
                .ok()
                .filter(|path| !path.as_os_str().is_empty() && Self::within_directory(path))
                .map(Cow::Borrowed);
            CacheKeyPath::Declared(Cow::Borrowed(declaration), relative)
        } else {
            CacheKeyPath::Path(Cow::Borrowed(path))
        }
    }

    /// The spelling of a configured directory key is safe when it stays below the source.
    pub(crate) fn directory_key<'p>(&'p self, path: &'p Path) -> CacheKeyPath<'p> {
        if path.is_absolute() {
            return self.key_path(path);
        }
        if let Some(declaration) = self.declaration.as_deref()
            && !Self::within_directory(path)
        {
            return CacheKeyPath::Declared(Cow::Borrowed(declaration), None);
        }
        CacheKeyPath::Path(Cow::Borrowed(path))
    }

    fn within_directory(path: &Path) -> bool {
        path.components()
            .all(|part| matches!(part, Component::CurDir | Component::Normal(_)))
    }

    pub(crate) fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        if self.declaration.is_none() {
            return fs_err::metadata(path);
        }
        path.metadata().map_err(|err| self.io_error(path, err))
    }

    pub(crate) fn read_to_string(&self, path: &Path) -> io::Result<String> {
        if self.declaration.is_none() {
            return fs_err::read_to_string(path);
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "Attach the protected path to I/O errors"
        )]
        std::fs::read_to_string(path).map_err(|err| self.io_error(path, err))
    }

    fn io_error(&self, path: &Path, source: io::Error) -> io::Error {
        #[derive(Debug, thiserror::Error)]
        #[error("{path}: {source}")]
        struct SourceError {
            path: CacheKeyPath<'static>,
            source: io::Error,
        }
        io::Error::new(
            source.kind(),
            SourceError {
                path: self.key_path(path).into_owned(),
                source,
            },
        )
    }

    pub(crate) fn walk_error<'e>(&'e self, err: &'e walkdir::Error) -> impl fmt::Display + 'e {
        fmt::from_fn(move |f| {
            let Some(path) = err.path().filter(|_| self.declaration.is_some()) else {
                return fmt::Display::fmt(err, f);
            };
            let path = self.key_path(path);
            if let Some(source) = err.io_error() {
                write!(f, "{path}: {source}")
            } else if let Some(ancestor) = err.loop_ancestor() {
                write!(
                    f,
                    "Filesystem loop: {path} points to {}",
                    self.key_path(ancestor)
                )
            } else {
                write!(f, "Failed to traverse {path}")
            }
        })
    }
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for CacheSource<'a> {
    fn from(path: &'a P) -> Self {
        Self::new(path.as_ref(), None)
    }
}

#[cfg(windows)]
#[test]
fn declared_cache_key_on_another_drive() {
    let declaration = "file://*******@example.org/demo";
    let source = CacheSource::new(
        Path::new(r"C:\private@example.org\demo"),
        Some(declaration.to_owned()),
    );
    let key = Path::new(r"D:\private@example.org\demo\key");
    assert_eq!(source.key_path(key).to_string(), declaration);
}
