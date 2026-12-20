//! Several sibling forks may prefer the same version under different markers.
//! Once the current environment has been checked against those markers, the
//! best rank of that version is given by one intersection of two bit sets.
//! Check coverage is shared across packages that use the same markers.

use std::{cmp::Reverse, sync::Mutex};

use either::Either;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use uv_distribution_types::IndexUrl;
use uv_pep508::MarkerTree;

use super::{Entry, ResolverEnvironment};

/// Only index lists long enough to benefit. Short lists retain the inline sort.
const MIN_ROWS: usize = 8;
pub(crate) type Entries<'a> = SmallVec<[&'a Entry; 3]>;

#[derive(Debug, Clone, Default)]
pub(crate) struct PinList {
    pub(crate) entries: Vec<Entry>,
    ranked: Option<Box<Ranked>>,
}

/// One bit per distinct marker, shared across packages. A zero mask means
/// this marker is beyond our capacity. Its lists keep the original sort.
#[derive(Debug, Default)]
pub(crate) struct PreferenceMarkers {
    ids: FxHashMap<MarkerTree, u64>,
    checked: Mutex<Option<Checks>>,
}

impl Clone for PreferenceMarkers {
    fn clone(&self) -> Self {
        Self {
            ids: self.ids.clone(),
            checked: Mutex::default(),
        }
    }
}

impl PreferenceMarkers {
    fn id(&mut self, marker: MarkerTree) -> u64 {
        if self.ids.len() < u64::BITS as usize {
            let next = 1 << self.ids.len();
            *self.ids.entry(marker).or_insert(next)
        } else {
            self.ids.get(&marker).copied().unwrap_or(0)
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Checks {
    /// The bits learned during ordinary sorts of this environment.
    environment: MarkerTree,
    seen: u64,
    matching: u64,
}

impl Checks {
    fn includes(
        &mut self,
        markers: &PreferenceMarkers,
        entry: &Entry,
        env: &ResolverEnvironment,
    ) -> bool {
        let marker = entry.marker().pep508();
        let id = markers.ids.get(&marker).copied().unwrap_or_default();
        if self.seen & id != 0 {
            return self.matching & id != 0;
        }
        let included = env.included_by_marker(marker);
        self.seen |= id;
        if included {
            self.matching |= id;
        }
        included
    }
}

#[derive(Debug, Clone, Default)]
struct Ranked {
    classes: SmallVec<[Occurrences; 1]>,
    required: u64,
}

#[derive(Debug, Clone)]
struct Occurrences {
    first: usize,
    markers: u64,
}

impl Ranked {
    /// For a stable version, implicit-index selection treats every
    /// occurrence identically. Rank that version by its best marker.
    fn add(&mut self, markers: &mut PreferenceMarkers, rows: &[Entry], pos: usize) -> bool {
        let entry = &rows[pos];
        let version = entry.pin.version();
        if version.any_prerelease() {
            return false;
        }
        let id = markers.id(entry.marker().pep508());
        if id == 0 {
            return false;
        }
        self.required |= id;
        let existing = self
            .classes
            .binary_search_by_key(&version, |c| rows[c.first].pin.version());
        match existing {
            Ok(i) => {
                let c = &mut self.classes[i];
                c.markers |= id;
                *rows[c.first].pin.version().release() == *version.release()
            }
            Err(i) => {
                if self.classes.len() == 16 {
                    return false;
                }
                self.classes.insert(
                    i,
                    Occurrences {
                        first: pos,
                        markers: id,
                    },
                );
                true
            }
        }
    }
}

impl PinList {
    pub(super) fn push(&mut self, entry: Entry, markers: &mut PreferenceMarkers) {
        self.entries.push(entry);
        if self.entries.len() == MIN_ROWS {
            let mut ranked = Ranked::default();
            if (0..MIN_ROWS).all(|pos| ranked.add(markers, &self.entries, pos)) {
                self.ranked = Some(Box::new(ranked));
            }
        } else if let Some(ranked) = &mut self.ranked
            && !ranked.add(markers, &self.entries, self.entries.len() - 1)
        {
            self.ranked = None;
        }
    }

    pub(crate) fn order(
        &self,
        markers: &PreferenceMarkers,
        env: &ResolverEnvironment,
        index: Option<&IndexUrl>,
        highest: bool,
    ) -> Entries<'_> {
        if self.entries.len() >= MIN_ROWS
            && index.is_none()
            && let Some(environment) = env.fork_markers()
        {
            return self.order_long(markers, env, environment, highest);
        }
        self.sort(index, highest, |entry| {
            env.included_by_marker(entry.marker().pep508())
        })
    }

    fn sort(
        &self,
        index: Option<&IndexUrl>,
        highest: bool,
        mut matches: impl FnMut(&Entry) -> bool,
    ) -> Entries<'_> {
        let mut entries: Entries<'_> = self.entries.iter().collect();
        entries.retain(|row| index.is_none_or(|index| row.index.matches(index)));
        entries.sort_by_key(|e| {
            let v = e.pin.version();
            let key = if highest {
                Either::Left(v)
            } else {
                Either::Right(Reverse(v))
            };
            Reverse((matches(e), key))
        });
        entries
    }

    #[inline(never)]
    fn order_long(
        &self,
        markers: &PreferenceMarkers,
        env: &ResolverEnvironment,
        environment: MarkerTree,
        highest: bool,
    ) -> Entries<'_> {
        // Copy the bits so we never hold this lock during marker operations.
        let mut checks = markers
            .checked
            .lock()
            .expect("marker checks poisoned")
            .filter(|c| c.environment == environment)
            .unwrap_or(Checks {
                environment,
                seen: 0,
                matching: 0,
            });
        if let Some(ranked) = &self.ranked
            && ranked.required & !checks.seen == 0
        {
            let mut rows = Entries::new();
            let order = ranked.classes.iter();
            let order = if highest {
                Either::Left(order.rev())
            } else {
                Either::Right(order)
            };
            for included in [true, false] {
                for class in order.clone() {
                    if (class.markers & checks.matching != 0) == included {
                        rows.push(&self.entries[class.first]);
                    }
                }
            }
            return rows;
        }
        // Preserve the order of first marker tests. Later recursive
        // intersections can depend on the results these tests intern.
        let rows = self.sort(None, highest, |e| checks.includes(markers, e, env));
        *markers.checked.lock().expect("marker checks poisoned") = Some(checks);
        rows
    }
}
