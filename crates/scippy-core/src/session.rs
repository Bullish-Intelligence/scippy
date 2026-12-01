//! A session keeps resolution results between calls of [`index`](crate::index).
//!
//! The first call of a session indexes the project as a plain call does. It records the result of
//! the search for each reference, with the lookups that the search made. A later call asks the
//! same lookups of the new database. A reference whose lookups give the same answers keeps its
//! result. Other references search again. The output equals the output of a clean index,
//! byte for byte. A test checks this for every kind of edit that the suite covers.
//!
//! # Limits
//!
//! - The memo lives in the memory of one process. A new process starts cold. Dropping the
//!   session frees the memo. A run of `scippy index` with a graph cache has no session. It keeps
//!   the same memo in the cache file, and a later process loads it (see the README, "The stored
//!   memo").
//! - The memo replaces the search stage only. Parsing, extraction, the graph build, reconcile,
//!   identities, and the output run in full on every call. The graph cache (see
//!   [`IndexRequest::graph_cache`]) spares the graph build.
//! - The memo costs memory: about the size of the path signatures and the results of all
//!   references. [`Session::retained_bytes`] gives an estimate.
//! - One call at a time. [`Session::index`] takes `&mut self`.
//!
//! # When the memo falls back to a whole shard
//!
//! The memo has one entry for each shard of each pack of each project root. An entry is valid
//! when its fingerprint matches. The fingerprint covers these inputs:
//!
//! - the resolve limits of the request,
//! - the stack graph rules, the grammar, and the dialects of the pack,
//! - the external assets of the pack, such as the builtins, and the shadow-aware flag,
//! - the support files of the shard and the file list that they read,
//! - the id of the pack and the key of its graph cache.
//!
//! A change to any of them drops the whole entry. Every reference of that shard then searches
//! again, and the call stores a new entry. The run reports the drop in
//! [`ShardRun::fallback`]. A shard that the memo has not seen has [`ShardRun::cold`] set.
//!
//! Smaller changes do not drop the entry. A changed file searches its references again. Any
//! reference whose lookups give another answer searches again, such as a reference to a name that
//! another file now defines. The other references keep their results. A new root, a new pack, or
//! a new shard name starts cold. A call that does not touch an entry drops it when the call ends,
//! so a deleted shard does not stay in memory.
//!
//! The memo of one pack never evicts the memo of another pack. A project with Python and
//! TypeScript files keeps both.
//!
//! # Example
//!
//! ```no_run
//! use scippy_core::{IndexMode, IndexRequest, LanguagePack, Session};
//!
//! fn reindex(packs: &[&dyn LanguagePack]) -> Result<(), scippy_core::ScippyError> {
//!     let mut session = Session::new();
//!     let request = IndexRequest::new("/path/to/project", "/path/to/index.scip");
//!     session.index(&request, packs, IndexMode::Write)?; // the first call searches everything
//!     // ... edit files ...
//!     session.index(&request, packs, IndexMode::Write)?; // a later call reuses results
//!     for run in session.take_runs() {
//!         println!("{}: {} of {} references reused", run.shard, run.reused, run.refs_total);
//!     }
//!     Ok(())
//! }
//! ```

use crate::bindings::{ResolveMemo, ShardRun};
use crate::error::ScippyError;
use crate::language::LanguagePack;
use crate::{IndexMode, IndexOutput, IndexRequest};

/// A long-lived indexer that reuses resolution results between calls. See the module docs.
///
/// `scippy index` does not use a session. It stores its memo in the graph cache file.
#[derive(Debug, Default)]
pub struct Session {
    memo: ResolveMemo,
}

impl Session {
    /// Start a session with an empty memo.
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a session in audit mode. Each call also searches every reference again and compares
    /// the new result with the decision of the memo. [`ShardRun::audit_unsound`] counts the wrong
    /// reuses. It must stay zero. The mode is slower than a plain call. It exists for tests.
    #[doc(hidden)]
    pub fn audited() -> Self {
        Self {
            memo: ResolveMemo::new(true),
        }
    }

    /// Index the project as [`index`](crate::index) does, and reuse the results of earlier calls
    /// of this session.
    pub fn index(
        &mut self,
        request: &IndexRequest,
        languages: &[&dyn LanguagePack],
        mode: IndexMode,
    ) -> Result<IndexOutput, ScippyError> {
        let mut request = request.clone();
        request.memo = Some(self.memo.clone());
        self.memo.begin_run();
        let output = crate::index(&request, languages, mode)?;
        self.memo.end_run();
        Ok(output)
    }

    /// What the memo did for each shard in the calls since the last time you asked. It empties
    /// the list.
    pub fn take_runs(&mut self) -> Vec<ShardRun> {
        self.memo.take_runs()
    }

    /// An estimate of the memory that the memo holds, in bytes. It sums the sizes of the tables.
    pub fn retained_bytes(&self) -> usize {
        self.memo.retained_bytes()
    }

    /// Drop the whole memo. The next call starts cold.
    pub fn forget(&mut self) {
        self.memo.forget();
    }
}
