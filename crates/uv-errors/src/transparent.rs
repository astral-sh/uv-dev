use std::error::Error;
use std::sync::Arc;

/// Access the error whose message and source chain a transparent wrapper forwards.
///
/// `#[derive(TransparentError)]` uses the `#[error(transparent)]` variants of a
/// `thiserror` enum. A variant with its own message is presented independently
/// and its cause is available through [`Error::source`].
pub trait TransparentError: Error {
    fn transparent_error(&self) -> Option<&(dyn Error + 'static)>;
}

/// Normalize a transparent field to the error a consumer can downcast.
/// Method lookup borrows the field directly for pointer containers. For a
/// concrete error it borrows the reference once more, keeping the error itself.
pub trait ErrorRef<'a> {
    type Target: Error + ?Sized + 'static;

    fn error_ref(self) -> &'a Self::Target;
}

impl<'a, T: Error + 'static> ErrorRef<'a> for &&'a T {
    type Target = T;

    fn error_ref(self) -> &'a T {
        self
    }
}

impl<'a, T: Error + ?Sized + 'static> ErrorRef<'a> for &'a Box<T> {
    type Target = T;

    fn error_ref(self) -> &'a T {
        self
    }
}

impl<'a, T: Error + ?Sized + 'static> ErrorRef<'a> for &'a Arc<T> {
    type Target = T;

    fn error_ref(self) -> &'a T {
        self
    }
}

// `anyhow::Error` dereferences to its erased error.
impl<'a> ErrorRef<'a> for &'a (dyn Error + Send + Sync + 'static) {
    type Target = dyn Error + Send + Sync;

    fn error_ref(self) -> &'a Self::Target {
        self
    }
}
