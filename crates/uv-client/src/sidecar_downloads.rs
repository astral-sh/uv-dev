use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustc_hash::FxHashMap;
use uv_distribution_types::IndexUrl;
use uv_normalize::PackageName;

#[derive(Debug)]
struct Download {
    index: IndexUrl,
    sequence: usize,
}

/// The last index that served a validated sidecar body for each package name.
#[derive(Debug, Default)]
pub struct RecentSidecarDownloads {
    writes: AtomicUsize,
    latest: Mutex<FxHashMap<PackageName, Download>>,
}

/// Only consider downloads observed since the current solve began.
#[derive(Clone, Copy, Debug)]
pub struct SidecarObserver<'a> {
    downloads: &'a RecentSidecarDownloads,
    start: usize,
}

impl RecentSidecarDownloads {
    const CAPACITY: usize = 1024;

    pub fn observe(&self) -> SidecarObserver<'_> {
        SidecarObserver {
            downloads: self,
            start: self.writes.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn record(&self, name: &PackageName, index: &IndexUrl) {
        let mut latest = self.latest.lock().unwrap();
        let sequence = self.writes.load(Ordering::Relaxed).saturating_add(1);
        if let Some(previous) = latest.get_mut(name) {
            if previous.index != *index {
                previous.index.clone_from(index);
            }
            previous.sequence = sequence;
        } else {
            // Bound memory in long-lived clients. A missing entry suppresses
            // optional work until the next download for that name.
            if latest.len() == Self::CAPACITY {
                latest.clear();
            }
            latest.insert(
                name.clone(),
                Download {
                    index: index.clone(),
                    sequence,
                },
            );
        }
        // Writers are serialized by the mutex. A reader racing this store
        // may miss a scheduling hint. The entries themselves are always read
        // under the mutex.
        self.writes.store(sequence, Ordering::Relaxed);
    }
}

impl SidecarObserver<'_> {
    /// Cache hits leave the counter unchanged, even on a reused client.
    pub fn observed_any(&self) -> bool {
        self.downloads.writes.load(Ordering::Relaxed) > self.start
    }

    pub fn contains(&self, name: &PackageName, index: &IndexUrl) -> bool {
        self.downloads
            .latest
            .lock()
            .unwrap()
            .get(name)
            .is_some_and(|entry| entry.sequence > self.start && entry.index == *index)
    }
}

#[cfg(test)]
mod tests {
    use uv_normalize::PackageName;

    use super::RecentSidecarDownloads;

    fn package(i: usize) -> PackageName {
        PackageName::from_owned(format!("package-{i}")).unwrap()
    }

    #[test]
    fn overlapping_observers_on_a_shared_client() {
        let history = RecentSidecarDownloads::default();
        let a = "https://a.example/simple".parse().unwrap();
        let b = "https://b.example/simple".parse().unwrap();
        let first = history.observe();
        history.record(&package(0), &a);

        let second = history.observe();
        assert!(first.contains(&package(0), &a));
        assert!(!second.observed_any());
        history.record(&package(1), &a);
        assert!(second.observed_any());
        assert!(!second.contains(&package(0), &a));
        assert!(second.contains(&package(1), &a));

        history.record(&package(0), &b);
        for observer in [first, second] {
            assert!(observer.contains(&package(0), &b));
            assert!(!observer.contains(&package(0), &a));
        }
    }

    #[test]
    fn bound_the_number_of_names() {
        let history = RecentSidecarDownloads::default();
        let index = "https://a.example/simple".parse().unwrap();
        let observer = history.observe();
        let limit = RecentSidecarDownloads::CAPACITY;
        for i in 0..limit {
            history.record(&package(i), &index);
        }
        history.record(&package(0), &index);
        assert!(observer.contains(&package(1), &index));
        history.record(&package(limit), &index);
        assert!(!observer.contains(&package(1), &index));
        assert!(observer.contains(&package(limit), &index));
    }
}
