use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use uv_distribution_types::IndexUrl;
use uv_normalize::PackageName;

type Key = (PackageName, IndexUrl);

/// Recent package/index pairs for which a sidecar body was downloaded and validated.
///
/// Used to schedule optional reads. The body of a second release might already
/// be cached, and another download might displace an entry before it is read.
#[derive(Debug, Default)]
pub struct RecentSidecarDownloads(OnceLock<Mutex<VecDeque<Key>>>);

impl RecentSidecarDownloads {
    const CAPACITY: usize = 16;

    /// Has this client seen any sidecar downloads? Fresh cache hits leave
    /// the history uninitialized, so this check needs no lock.
    pub fn observed_any(&self) -> bool {
        self.0.get().is_some()
    }

    /// Whether a recent download matched this package and original index.
    pub fn contains(&self, name: &PackageName, index: &IndexUrl) -> bool {
        self.0.get().is_some_and(|recent| {
            recent
                .lock()
                .unwrap()
                .iter()
                .rev()
                .any(|(n, i)| n == name && i == index)
        })
    }

    pub(crate) fn record(&self, name: &PackageName, index: &IndexUrl) {
        let recent = self
            .0
            .get_or_init(|| Mutex::new(VecDeque::with_capacity(Self::CAPACITY)));
        let mut recent = recent.lock().unwrap();
        let key = if let Some(pos) = recent.iter().rposition(|(n, i)| n == name && i == index) {
            recent.remove(pos).expect("entry at the matched position")
        } else {
            if recent.len() == Self::CAPACITY {
                recent.pop_front();
            }
            (name.clone(), index.clone())
        };
        recent.push_back(key);
    }
}

#[cfg(test)]
mod tests {
    use uv_distribution_types::IndexUrl;
    use uv_normalize::PackageName;

    use super::RecentSidecarDownloads;

    #[test]
    fn evicts_the_least_recent_distinct_download() {
        let history = RecentSidecarDownloads::default();
        let a: IndexUrl = "https://a.example/simple".parse().unwrap();
        let b: IndexUrl = "https://b.example/simple".parse().unwrap();
        let name = |i| PackageName::from_owned(format!("project-{i}")).unwrap();
        assert!(!history.observed_any());
        assert!(!history.contains(&name(0), &a));

        for i in 0..RecentSidecarDownloads::CAPACITY {
            history.record(&name(i), &a);
        }
        assert!(history.observed_any());
        assert!(!history.contains(&name(0), &b));

        // Refresh the oldest download, then add a different index for it.
        history.record(&name(0), &a);
        history.record(&name(0), &b);
        assert!(history.contains(&name(0), &a));
        assert!(history.contains(&name(0), &b));
        assert!(!history.contains(&name(1), &a));
        assert!(history.contains(&name(2), &a));
    }
}
