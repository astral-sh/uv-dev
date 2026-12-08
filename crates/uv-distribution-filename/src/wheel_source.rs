use std::borrow::Cow;
use std::fmt;

use uv_normalize::PackageName;

use crate::{VariantLabel, WheelFilename};

/// A wheel filename or one of its fields, with its location for diagnostics.
///
/// A local filename can come from a protected component of a URL. The original drives validation
/// and cache lookup. Diagnostics can identify the wheel by its declaration in this case.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WheelSource<'a, T: Clone = WheelFilename> {
    value: Cow<'a, T>,
    declaration: Option<Cow<'a, str>>,
}

impl<'a> WheelSource<'a> {
    /// Use the protected declaration to identify a wheel whose filename cannot be displayed.
    pub fn new(filename: &'a WheelFilename, declaration: Option<String>) -> Self {
        Self {
            value: Cow::Borrowed(filename),
            declaration: declaration.map(Cow::Owned),
        }
    }

    /// A bounded key for the archive, its lock, and its revision pointer.
    pub fn cache_key(&self) -> String {
        let key = self.value.cache_key();
        if self.declaration.is_some() {
            // Cache paths can appear in filesystem errors and lock diagnostics.
            uv_cache_key::cache_digest(&key)
        } else {
            key
        }
    }

    /// The expected package name.
    pub fn name(&self) -> WheelSource<'_, PackageName> {
        self.field(&self.value.name)
    }

    /// The expected variant label.
    pub fn variant(&self) -> Option<WheelSource<'_, VariantLabel>> {
        self.value.variant().map(|label| self.field(label))
    }

    /// Own the filename for a read performed on another thread.
    pub fn into_owned(self) -> WheelSource<'static> {
        WheelSource {
            value: Cow::Owned(self.value.into_owned()),
            declaration: self.declaration.map(|value| Cow::Owned(value.into_owned())),
        }
    }
}

impl<T: Clone> WheelSource<'_, T> {
    /// The value from the actual filename.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// The value if the declaration permits displaying it in diagnostics.
    pub fn visible(&self) -> Option<&T> {
        self.declaration.is_none().then(|| self.value())
    }

    fn field<'b, U: Clone>(&'b self, field: &'b U) -> WheelSource<'b, U> {
        WheelSource {
            value: Cow::Borrowed(field),
            declaration: self.declaration.as_deref().map(Cow::Borrowed),
        }
    }
}

impl<'a, T: Clone> From<&'a T> for WheelSource<'a, T> {
    fn from(value: &'a T) -> Self {
        Self {
            value: Cow::Borrowed(value),
            declaration: None,
        }
    }
}

impl<'a, T: Clone> From<&'a WheelSource<'_, T>> for WheelSource<'a, T> {
    fn from(source: &'a WheelSource<'_, T>) -> Self {
        source.field(source.value())
    }
}

impl<T: Clone + fmt::Display> fmt::Display for WheelSource<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(declaration) = &self.declaration {
            write!(f, "{}", declaration.escape_debug())
        } else {
            fmt::Display::fmt(&self.value, f)
        }
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for WheelSource<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(declaration) = &self.declaration {
            fmt::Debug::fmt(declaration, f)
        } else {
            fmt::Debug::fmt(&self.value, f)
        }
    }
}
