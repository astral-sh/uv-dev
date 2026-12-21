use uv_distribution_types::RequiresPython;
use uv_pep440::{VersionSpecifier, VersionSpecifiers};
use uv_pep508::{
    MarkerExpression, MarkerTree, MarkerValueVersion,
    marker::local::{Arena, Marker},
};

fn floor<'id>(arena: &Arena<'id>, specifier: Option<VersionSpecifier>) -> Marker<'id> {
    let Some(specifier) = specifier else {
        return arena.import(MarkerTree::TRUE);
    };
    arena.expression(MarkerExpression::Version {
        key: MarkerValueVersion::PythonFullVersion,
        specifier,
    })
}

/// As in `RequiresPython::is_contained_by`, the Requires-Python check uses only
/// the release-version lower bound.
pub(super) fn requires_python<'id>(
    arena: &Arena<'id>,
    spec: Option<&VersionSpecifiers>,
) -> Marker<'id> {
    floor(
        arena,
        spec.and_then(|s| {
            RequiresPython::from_specifiers(s.clone())
                .range()
                .lower()
                .specifier()
        }),
    )
}

/// The ordinary solver checks whether a wheel fits below the fork's
/// Python upper bound. If the solver later splits a cell, that upper
/// bound may shrink. At Python version v, having some wheel at or
/// below v is sufficient for every such check. Existence, even for a
/// different Python implementation, is what the ordinary solver asks.
pub(super) fn wheel_floor<'id>(arena: &Arena<'id>, coverage: MarkerTree) -> Marker<'id> {
    if coverage.is_false() {
        return arena.import(MarkerTree::FALSE);
    }
    let lower = crate::marker::requires_python(coverage).and_then(|r| r.lower().specifier());
    floor(arena, lower)
}
