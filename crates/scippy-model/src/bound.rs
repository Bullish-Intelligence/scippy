//! How far a search went: the bounds that stop a search and the cost of the searches.

use serde::{Deserialize, Serialize};

/// Why a search stopped before it finished. A bounded result can lack ends.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    bincode::Encode,
    bincode::Decode,
)]
#[serde(rename_all = "kebab-case")]
pub enum Bound {
    Work,
    QueueLength,
    ArenaCells,
    /// The search panicked. The adapter caught the panic.
    Failed,
}

impl Bound {
    /// The stable name of the bound, for the trace, the snapshot, and the database.
    pub fn code(self) -> &'static str {
        match self {
            Bound::Work => "work",
            Bound::QueueLength => "queue-length",
            Bound::ArenaCells => "arena-cells",
            Bound::Failed => "failed",
        }
    }

    /// The bound with this stable name, or `None` for an unknown name.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "work" => Some(Bound::Work),
            "queue-length" => Some(Bound::QueueLength),
            "arena-cells" => Some(Bound::ArenaCells),
            "failed" => Some(Bound::Failed),
            _ => None,
        }
    }

    /// The same bound as a [`KeptBound`], or `None` for [`Bound::Failed`].
    pub fn kept(self) -> Option<KeptBound> {
        match self {
            Bound::Work => Some(KeptBound::Work),
            Bound::QueueLength => Some(KeptBound::QueueLength),
            Bound::ArenaCells => Some(KeptBound::ArenaCells),
            Bound::Failed => None,
        }
    }
}

/// A bound that stopped the search of a resolved reference. The result is the nearest binding,
/// and other targets can exist.
///
/// A panic ([`Bound::Failed`]) gives no such guarantee, so it is not a kept bound. A search that
/// panicked has the outcome `Bounded`, never `Resolved`. This type makes the other case
/// impossible: `Resolved { limit: Some(Bound::Failed) }` cannot be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeptBound {
    Work,
    QueueLength,
    ArenaCells,
}

impl KeptBound {
    /// The stable name of the bound. It is the name of the same [`Bound`].
    pub fn code(self) -> &'static str {
        Bound::from(self).code()
    }

    /// The kept bound with this stable name, or `None` for an unknown name, and for `failed`.
    pub fn from_code(code: &str) -> Option<Self> {
        Bound::from_code(code)?.kept()
    }
}

impl From<KeptBound> for Bound {
    fn from(bound: KeptBound) -> Self {
        match bound {
            KeptBound::Work => Bound::Work,
            KeptBound::QueueLength => Bound::QueueLength,
            KeptBound::ArenaCells => Bound::ArenaCells,
        }
    }
}

/// The cost of the searches of one run, from the counters of the stitcher.
///
/// The counts hold no time. They are the same for each run of the same input and the same
/// limits, with any number of jobs: sums and maxima do not depend on the order of the searches.
/// A search that failed or panicked gives no counters, so it is not in these counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, bincode::Encode, bincode::Decode)]
pub struct SearchWork {
    /// The number of searches that returned counters. One search runs for each reference node.
    pub searches: usize,
    /// The work of all searches, added. One unit is one path that a search extends or one
    /// candidate that it tries.
    pub work_total: usize,
    /// The work of the largest search.
    pub work_max: usize,
    /// The longest queue of paths that waited for extension in one search.
    pub queue_length_max: usize,
    /// The most cells that one search added to the path arenas.
    pub arena_cells_max: usize,
}

impl SearchWork {
    /// Count one search with its counters.
    pub fn record(&mut self, work: usize, queue_length: usize, arena_cells: usize) {
        self.searches += 1;
        self.work_total += work;
        self.work_max = self.work_max.max(work);
        self.queue_length_max = self.queue_length_max.max(queue_length);
        self.arena_cells_max = self.arena_cells_max.max(arena_cells);
    }

    /// Add the counts of another set of searches: sum the totals, take the maxima.
    pub fn merge(&mut self, other: &SearchWork) {
        self.searches += other.searches;
        self.work_total += other.work_total;
        self.work_max = self.work_max.max(other.work_max);
        self.queue_length_max = self.queue_length_max.max(other.queue_length_max);
        self.arena_cells_max = self.arena_cells_max.max(other.arena_cells_max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_search_that_did_not_panic_is_a_kept_bound() {
        for bound in [Bound::Work, Bound::QueueLength, Bound::ArenaCells] {
            let kept = bound.kept().expect("a kept bound");
            assert_eq!(Bound::from(kept), bound);
            assert_eq!(kept.code(), bound.code());
            assert_eq!(KeptBound::from_code(bound.code()), Some(kept));
        }
        assert_eq!(Bound::Failed.kept(), None);
        assert_eq!(KeptBound::from_code("failed"), None);
        assert_eq!(KeptBound::from_code("no-such-bound"), None);
        // The text form of a reference rejects `failed` as a limit.
        assert!(serde_json::from_str::<KeptBound>(r#""failed""#).is_err());
        assert_eq!(
            serde_json::from_str::<KeptBound>(r#""arena-cells""#).unwrap(),
            KeptBound::ArenaCells
        );
    }

    #[test]
    fn no_search_gives_zero_counts() {
        let work = SearchWork::default();
        assert_eq!(work.searches, 0);
        assert_eq!(work.work_total, 0);
        assert_eq!(work.work_max, 0);
        assert_eq!(work.queue_length_max, 0);
        assert_eq!(work.arena_cells_max, 0);
        let mut empty = SearchWork::default();
        empty.merge(&SearchWork::default());
        assert_eq!(empty, SearchWork::default());
    }

    #[test]
    fn record_sums_the_work_and_keeps_the_maxima() {
        let mut work = SearchWork::default();
        work.record(10, 3, 100);
        work.record(40, 2, 50);
        work.record(5, 9, 70);
        assert_eq!(work.searches, 3);
        assert_eq!(work.work_total, 55);
        assert_eq!(work.work_max, 40);
        assert_eq!(work.queue_length_max, 9);
        assert_eq!(work.arena_cells_max, 100);
        assert!(work.work_max <= work.work_total);
    }

    #[test]
    fn merge_is_the_same_as_recording_every_search_in_any_order() {
        let searches = [(10, 3, 100), (40, 2, 50), (5, 9, 70), (0, 0, 0)];
        let part = |items: &[(usize, usize, usize)]| {
            let mut work = SearchWork::default();
            for &(w, q, a) in items {
                work.record(w, q, a);
            }
            work
        };
        let all = part(&searches);
        let (first, second) = (part(&searches[..1]), part(&searches[1..]));
        let mut forward = first;
        forward.merge(&second);
        let mut backward = second;
        backward.merge(&first);
        assert_eq!(forward, all);
        assert_eq!(backward, all);
    }
}
