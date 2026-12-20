//! Specialize a dependency graph to one of uv's disjoint Python regions.
//! Dependencies may have been added before the last split. A range that
//! applied in the parent need not apply to the same package in the child.
use pubgrub::Ranges as Range;
use rustc_hash::{FxHashMap, FxHashSet};
use uv_pep440::Version;
use uv_pep508::{CanonicalMarkerValueVersion, MarkerTree, MarkerTreeKind};

fn python(tree: MarkerTree) -> Option<Range<Version>> {
    match tree.kind() {
        MarkerTreeKind::True => Some(Range::full()),
        MarkerTreeKind::Version(m) if m.key() == CanonicalMarkerValueVersion::PythonFullVersion => {
            let mut domain = Range::empty();
            for (r, value) in m.edges() {
                if value.is_true() {
                    domain = domain.union(r);
                } else if !value.is_false() {
                    return None;
                }
            }
            Some(domain)
        }
        _ => None,
    }
}

pub(super) struct Domain {
    versions: Range<Version>,
    cache: FxHashMap<MarkerTree, bool>,
}
impl Domain {
    pub(super) fn new(marker: MarkerTree, target: MarkerTree) -> Option<Self> {
        Some(Self {
            versions: python(marker)?.intersection(&python(target)?),
            cache: FxHashMap::default(),
        })
    }
    pub(super) fn includes(&mut self, marker: MarkerTree) -> bool {
        marker.is_true()
            || *self
                .cache
                .entry(marker)
                .or_insert_with(|| intersects(marker, &self.versions))
    }
}
fn intersects(tree: MarkerTree, domain: &Range<Version>) -> bool {
    if domain.is_empty() {
        return false;
    }
    let mut seen = FxHashSet::default();
    let mut todo = vec![tree];
    while let Some(node) = todo.pop() {
        if !seen.insert(node) {
            continue;
        }
        match node.kind() {
            MarkerTreeKind::True => return true,
            MarkerTreeKind::False => (),
            MarkerTreeKind::Version(m)
                if m.key() == CanonicalMarkerValueVersion::PythonFullVersion =>
            {
                // In the ordered diagram no child can test this key again.
                if m.edges()
                    .any(|(r, k)| !k.is_false() && !domain.is_disjoint(r))
                {
                    return true;
                }
            }
            MarkerTreeKind::Version(m) => todo.extend(m.edges().map(|(_, k)| k)),
            MarkerTreeKind::VersionString(m) => todo.extend(m.edges().map(|(_, k)| k)),
            MarkerTreeKind::String(m) => todo.extend(m.children().map(|(_, k)| k)),
            MarkerTreeKind::Contains(m) => todo.extend(m.children().map(|(_, k)| k)),
            MarkerTreeKind::In(m) => todo.extend(m.children().map(|(_, k)| k)),
            MarkerTreeKind::Extra(m) => todo.extend(m.children().map(|(_, k)| k)),
            MarkerTreeKind::List(m) => todo.extend(m.children().map(|(_, k)| k)),
        }
    }
    false
}
