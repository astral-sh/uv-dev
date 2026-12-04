use std::error::Error;

use uv_errors::Diagnostic;

use crate::{NoSolutionError, ResolveError};

/// Resolve retained requirement locations without changing the resolver error or its sources.
pub fn diagnostic_for_error<'a>(error: &'a (dyn Error + 'static)) -> Option<Diagnostic<'a>> {
    // NoSolution is transparent, so its payload is absent from the source chain.
    if let Some(ResolveError::NoSolution(no_solution)) = error
        .downcast_ref::<ResolveError>()
        .or_else(|| error.downcast_ref::<Box<ResolveError>>().map(AsRef::as_ref))
    {
        return no_solution.diagnostic();
    }
    error
        .downcast_ref::<NoSolutionError>()
        .or_else(|| {
            error
                .downcast_ref::<Box<NoSolutionError>>()
                .map(AsRef::as_ref)
        })?
        .diagnostic()
}
