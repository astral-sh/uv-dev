use std::io;

use uv_errors::TransparentError;

type Boxed = Box<io::Error>;

#[derive(Debug, thiserror::Error, TransparentError)]
enum Error {
    #[error(transparent)]
    Direct(io::Error),
    #[error(transparent)]
    Boxed { error: Boxed },
    #[error(transparent)]
    Erased(anyhow::Error),
    #[error("failure reading metadata")]
    Context(#[source] io::Error),
}

/// A consumer can downcast to the concrete error that supplies the message.
#[test]
fn transparent_errors() {
    let direct = Error::Direct(io::Error::other("failure"));
    let boxed = Error::Boxed {
        error: Box::new(io::Error::other("failure")),
    };
    let erased = Error::Erased(io::Error::other("failure").into());
    let context = Error::Context(io::Error::other("failure"));

    assert!(direct.transparent_error().unwrap().is::<io::Error>());
    assert!(boxed.transparent_error().unwrap().is::<io::Error>());
    assert!(erased.transparent_error().unwrap().is::<io::Error>());
    assert!(context.transparent_error().is_none());
}
