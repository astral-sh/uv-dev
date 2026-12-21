//! The marker region of a universal fork.
use std::fmt;
use std::sync::{Arc, Mutex};

use uv_pep508::MarkerTree;

use crate::FxHashbrownMap;

/// While comparing workspace decisions across forks, record every question
/// the resolver asks about this region. Temporary environment clones share
/// the same record.
#[derive(Clone)]
pub(super) struct ForkMarkers {
    region: MarkerTree,
    record: Option<Arc<Mutex<Option<MarkerTests>>>>,
}

#[derive(Default)]
pub(in crate::resolver) struct MarkerTests(FxHashbrownMap<MarkerTree, bool>);

impl From<MarkerTree> for ForkMarkers {
    fn from(region: MarkerTree) -> Self {
        Self {
            region,
            record: None,
        }
    }
}

impl ForkMarkers {
    pub(super) fn record(&mut self, enabled: bool) {
        self.record = enabled.then(|| Arc::new(Mutex::new(Some(MarkerTests::default()))));
    }

    pub(super) fn finish(&mut self) -> Option<MarkerTests> {
        self.record.take()?.lock().ok()?.take()
    }

    /// Once the raw region escapes, the intersection tests alone may no
    /// longer explain the decisions. Discard the shared record.
    pub(super) fn region(&self) -> MarkerTree {
        if let Some(record) = &self.record
            && let Ok(mut record) = record.lock()
        {
            *record = None;
        }
        self.region
    }

    pub(super) fn intersects(&self, marker: MarkerTree) -> bool {
        let check = || !self.region.is_disjoint(marker);
        if let Some(record) = &self.record
            && let Ok(mut record) = record.lock()
            && let Some(tests) = record.as_mut()
        {
            return *tests.0.entry(marker).or_insert_with(check);
        }
        check()
    }

    pub(super) fn show_split(&self) -> bool {
        !self.region.is_true()
    }
}

impl PartialEq for ForkMarkers {
    fn eq(&self, other: &Self) -> bool {
        self.region() == other.region()
    }
}
impl Eq for ForkMarkers {}

impl fmt::Debug for ForkMarkers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.region.fmt(f)
    }
}

impl MarkerTests {
    pub(in crate::resolver) fn matches(&self, env: &super::ResolverEnvironment) -> bool {
        self.0
            .iter()
            .all(|(&marker, &included)| env.included_by_marker(marker) == included)
    }
}
