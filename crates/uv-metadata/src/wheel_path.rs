use std::borrow::Cow;
use std::io;
use std::path::Path;

use uv_distribution_types::BuiltDist;

/// A local wheel and the source to use when identifying it in diagnostics.
/// Interpreting a URL as a filesystem path can embed its credentials in a
/// directory name. Keep that path confined to filesystem operations.
pub struct WheelPath<'a> {
    path: Cow<'a, Path>,
    declaration: Option<String>,
}

impl<'a> WheelPath<'a> {
    /// Identify a wheel by its protected declaration if its path contains credentials.
    pub fn new(path: &'a Path, dist: &BuiltDist) -> Self {
        let declaration = match dist {
            BuiltDist::Path(wheel) => wheel
                .url
                .redacted_path_url()
                .map(|url| url.escape_debug().to_string()),
            BuiltDist::Registry(_) | BuiltDist::GitPath(_) | BuiltDist::DirectUrl(_) => None,
        };
        Self {
            path: Cow::Borrowed(path),
            declaration,
        }
    }

    /// Own the path for a read performed on another thread.
    pub fn into_owned(self) -> WheelPath<'static> {
        WheelPath {
            path: Cow::Owned(self.path.into_owned()),
            declaration: self.declaration,
        }
    }

    /// The path to report when a wheel read fails.
    pub fn reported_path(&self) -> &Path {
        self.declaration
            .as_deref()
            .map_or(self.path.as_ref(), Path::new)
    }

    /// Read the filesystem metadata used to check whether the cache is current.
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        if self.declaration.is_some() {
            #[expect(
                clippy::disallowed_methods,
                reason = "fs_err includes the physical path in metadata errors"
            )]
            std::fs::metadata(self.path.as_ref())
        } else {
            fs_err::metadata(self.path.as_ref())
        }
    }

    /// Open the wheel for reading, using the declaration in subsequent I/O errors.
    pub fn open(&self) -> io::Result<fs_err::File> {
        if let Some(declaration) = self.declaration.as_deref() {
            #[expect(
                clippy::disallowed_types,
                reason = "fs_err includes the physical path in open errors"
            )]
            let file = std::fs::File::open(self.path.as_ref())?;
            Ok(fs_err::File::from_parts(file, declaration))
        } else {
            fs_err::File::open(self.path.as_ref())
        }
    }

    /// Open the wheel asynchronously using the same diagnostic location as [`Self::open`].
    pub async fn open_async(&self) -> io::Result<fs_err::tokio::File> {
        if let Some(declaration) = self.declaration.as_deref() {
            #[expect(
                clippy::disallowed_types,
                reason = "fs_err includes the physical path in open errors"
            )]
            let file = tokio::fs::File::open(self.path.as_ref()).await?;
            Ok(fs_err::tokio::File::from_parts(file, declaration))
        } else {
            fs_err::tokio::File::open(self.path.as_ref()).await
        }
    }
}

impl<'a, T: AsRef<Path> + ?Sized> From<&'a T> for WheelPath<'a> {
    fn from(path: &'a T) -> Self {
        Self {
            path: Cow::Borrowed(path.as_ref()),
            declaration: None,
        }
    }
}
