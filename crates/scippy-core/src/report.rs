//! Diagnostics and the outcome counts of an indexing run.

use std::collections::BTreeMap;
use std::fmt;

use crate::loss::LossReason;

/// How serious a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, bincode::Encode, bincode::Decode)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// The pipeline stage that raised a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, bincode::Encode, bincode::Decode)]
pub enum Stage {
    Discover,
    Parse,
    Extract,
    Bind,
    Reconcile,
    Identity,
    Emit,
}

/// A non-fatal problem. The index can still be valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub stage: Stage,
    /// Project-relative path of the file, when the problem belongs to one file.
    pub file: Option<String>,
    /// Byte span in the file, when the problem belongs to one span.
    pub range: Option<(u32, u32)>,
    /// Stable machine-readable identifier, for example `symlink-skipped`.
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        };
        write!(f, "{severity}[{}]", self.code)?;
        if let Some(file) = &self.file {
            write!(f, " {file}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// A file that the run accepted for indexing and did not index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LostFile {
    /// The project-relative path.
    pub path: String,
    /// The id of the language pack that accepts the file, when one pack does.
    pub pack: Option<String>,
    /// Where the run read a file that lies outside the project root.
    pub real_path: Option<String>,
    /// Why the run did not index the file. The code of the reason is the code of the diagnostic
    /// that reports it.
    pub reason: LossReason,
    /// The SHA-256 of the bytes that the run read, when it read them.
    pub sha256: Option<String>,
}

/// What the policy made of the references that had two or more raw ends.
///
/// The count is per unique reference location. A raw end is a definition node
/// that the engine reached, before the reconciler joins it to a declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MultiTargetStats {
    /// Locations with two or more distinct raw ends, before the shadow filter.
    pub raw: usize,
    /// Resolved after the shadow filter dropped ends. A shadowed path loses to a path of higher
    /// precedence, for example a parameter that hides an outer name.
    pub shadow_filtered: usize,
    /// Resolved because one end joined to a declaration. The others were bindings,
    /// such as an import alias.
    pub alias_collapsed: usize,
    /// Resolved because one end joined to a declaration and another end is outside the
    /// project, for example a builtin. A local definition shadows the builtin.
    pub builtin_shadow: usize,
    /// Resolved because the language pack refused some ends as targets of the reference kind.
    pub pack_refused: usize,
    /// Resolved because the nearest-binding rule dropped value-flow ends.
    pub nearest_binding: usize,
    /// Resolved because several declarations share one symbol. An example is a rebound variable.
    pub same_symbol: usize,
    /// Two or more distinct symbols. No target.
    pub ambiguous: usize,
    /// No end joined to a declaration, or the symbols belong to another document. No target.
    pub unresolved: usize,
    /// A work bound stopped the search. No target.
    pub bounded: usize,
}

/// Reference locations that a bound stopped, by kind of bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoundedCounts {
    /// The search used all of `max_work`.
    pub work: usize,
    /// The queue of paths grew over `max_queue_len`.
    pub queue_length: usize,
    /// The search added more than `max_arena_cells` cells to the path arenas.
    pub arena_cells: usize,
    /// The search failed or panicked.
    pub failed: usize,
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

/// What the run did with the saved output of one shard (`IndexRequest::reuse_unchanged_roots`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootReuse {
    /// The folder of the shard, or `.` for the files that belong to no shard.
    pub shard: String,
    /// True when the run took the saved output. False when the run indexed the shard.
    pub reused: bool,
}

/// Counts and diagnostics from one indexing run.
///
/// The reference counts are per unique location in a document.
/// A location holds one or more reference nodes of the engine.
#[derive(Clone, Debug, Default)]
pub struct IndexReport {
    /// The run had a graph cache (`IndexRequest::graph_cache`).
    pub graph_cache_enabled: bool,
    /// File graphs loaded from the cache.
    pub graph_cache_hits: usize,
    /// File graphs built while the cache was enabled.
    pub graph_cache_misses: usize,
    /// Cache failures in the run, such as a lock timeout. The first failure turns the cache
    /// off. Each failure waits at most the cache timeout.
    pub graph_cache_failures: usize,
    /// The run asked to reuse the saved output of unchanged shards.
    pub root_reuse_enabled: bool,
    /// The outcome for each shard of the stack-graphs packs, in the order of the shards.
    pub root_reuse: Vec<RootReuse>,
    pub files_discovered: usize,
    /// Files that became documents.
    pub files_indexed: usize,
    /// Files that the run read or tried to read, and then skipped.
    pub files_skipped: usize,
    /// Files that another file shadows, so that no import reaches them. They are legal Python
    /// and do not count as skipped.
    pub files_shadowed: usize,
    /// Files that a pack accepts and the walker skipped before it read them: a symbolic link,
    /// a file over the size limit, a bad file name, or a file after the total limit.
    pub discovery_skipped: usize,
    pub declarations: usize,
    /// Occurrences written to the index.
    pub occurrences: usize,
    pub references_resolved: usize,
    /// Resolved references whose target is an external symbol, such as a builtin.
    /// The count is a part of `references_resolved`.
    pub references_external: usize,
    pub references_unresolved: usize,
    pub references_ambiguous: usize,
    /// Ambiguous references whose candidates are members of distinct classes: a union.
    /// The index has one occurrence for each candidate. The count is a part of
    /// `references_ambiguous`.
    pub references_union: usize,
    /// References whose search hit a work bound. They have no target.
    pub references_bounded: usize,
    /// The bounded references by kind of bound. The counts add up to `references_bounded`.
    pub bounded_by_kind: BoundedCounts,
    /// The cost of the searches that resolved the references.
    pub search_work: SearchWork,
    /// Why the unresolved references have no target, by stable reason code.
    pub unresolved_reasons: BTreeMap<&'static str, usize>,
    /// The `syntax_type` of the resolver ends that joined no declaration, with counts.
    pub unjoined_end_kinds: BTreeMap<String, usize>,
    pub multi_target: MultiTargetStats,
    pub diagnostics: Vec<Diagnostic>,
    /// Every accepted file that the run did not index, with its reason. A file skipped at
    /// discovery is here too. The list is complete after the run.
    pub lost_files: Vec<LostFile>,
    /// The input that producers lost and that no lost file row records, such as a manifest that
    /// does not parse or a root that the pack cannot list. The snapshot adds the lost files.
    /// Only [`IndexReport::lose`] adds one, so each loss has its diagnostic.
    pub(crate) losses: Vec<crate::loss::InputLoss>,
    /// The indexed files whose content on disk differs, at the end of the run, from the content
    /// that the run read once and indexed. The facts of such a file stay. Sorted by path.
    pub stale_files: Vec<String>,
    /// What the resolve memo did for each shard that a run with a graph cache resolved. The
    /// list is empty when the run has no graph cache, or when it did not resolve a shard.
    pub memo_runs: Vec<crate::bindings::ShardRun>,
}

impl IndexReport {
    /// Add the counts and the lists of a report that a later part of the run made. The lists
    /// of `other` come after the lists of `self`.
    pub(crate) fn merge(&mut self, other: IndexReport) {
        // The pattern names every field, so a new field fails to compile until it is merged.
        let IndexReport {
            graph_cache_enabled,
            graph_cache_hits,
            graph_cache_misses,
            graph_cache_failures,
            root_reuse_enabled,
            root_reuse,
            files_discovered,
            files_indexed,
            files_skipped,
            files_shadowed,
            discovery_skipped,
            declarations,
            occurrences,
            references_resolved,
            references_external,
            references_unresolved,
            references_ambiguous,
            references_union,
            references_bounded,
            bounded_by_kind,
            search_work,
            unresolved_reasons,
            unjoined_end_kinds,
            multi_target,
            diagnostics,
            lost_files,
            losses,
            stale_files,
            memo_runs,
        } = other;
        self.graph_cache_enabled |= graph_cache_enabled;
        self.graph_cache_hits += graph_cache_hits;
        self.graph_cache_misses += graph_cache_misses;
        self.graph_cache_failures += graph_cache_failures;
        self.root_reuse_enabled |= root_reuse_enabled;
        self.root_reuse.extend(root_reuse);
        self.files_discovered += files_discovered;
        self.files_indexed += files_indexed;
        self.files_skipped += files_skipped;
        self.files_shadowed += files_shadowed;
        self.discovery_skipped += discovery_skipped;
        self.declarations += declarations;
        self.occurrences += occurrences;
        self.references_resolved += references_resolved;
        self.references_external += references_external;
        self.references_unresolved += references_unresolved;
        self.references_ambiguous += references_ambiguous;
        self.references_union += references_union;
        self.references_bounded += references_bounded;
        self.bounded_by_kind.work += bounded_by_kind.work;
        self.bounded_by_kind.queue_length += bounded_by_kind.queue_length;
        self.bounded_by_kind.arena_cells += bounded_by_kind.arena_cells;
        self.bounded_by_kind.failed += bounded_by_kind.failed;
        self.search_work.merge(&search_work);
        for (reason, n) in unresolved_reasons {
            *self.unresolved_reasons.entry(reason).or_default() += n;
        }
        for (kind, n) in unjoined_end_kinds {
            *self.unjoined_end_kinds.entry(kind).or_default() += n;
        }
        let m = &mut self.multi_target;
        m.raw += multi_target.raw;
        m.shadow_filtered += multi_target.shadow_filtered;
        m.alias_collapsed += multi_target.alias_collapsed;
        m.builtin_shadow += multi_target.builtin_shadow;
        m.pack_refused += multi_target.pack_refused;
        m.nearest_binding += multi_target.nearest_binding;
        m.same_symbol += multi_target.same_symbol;
        m.ambiguous += multi_target.ambiguous;
        m.unresolved += multi_target.unresolved;
        m.bounded += multi_target.bounded;
        self.diagnostics.extend(diagnostics);
        self.lost_files.extend(lost_files);
        self.losses.extend(losses);
        self.stale_files.extend(stale_files);
        self.memo_runs.extend(memo_runs);
    }

    /// Record input that a producer lost. The diagnostic and the loss of `problem` both go into
    /// the report.
    pub fn lose(&mut self, problem: crate::loss::InputProblem) {
        let (diagnostic, loss) = problem.into_parts();
        self.diagnostics.push(diagnostic);
        self.losses.push(loss);
    }

    /// The number of references that kept their earlier result, over all memo runs.
    pub fn memo_reused(&self) -> usize {
        self.memo_runs.iter().map(|r| r.reused).sum()
    }

    /// The number of references that the memo runs searched again.
    pub fn memo_searched(&self) -> usize {
        self.memo_runs
            .iter()
            .map(|r| r.refs_total.saturating_sub(r.reused))
            .sum()
    }

    /// The number of shards that the run took from the saved output.
    pub fn root_reuse_hits(&self) -> usize {
        self.root_reuse.iter().filter(|r| r.reused).count()
    }

    /// The number of shards that the run indexed while root reuse was on.
    pub fn root_reuse_misses(&self) -> usize {
        self.root_reuse.iter().filter(|r| !r.reused).count()
    }
}

impl fmt::Display for IndexReport {
    /// The text summary of the run: counts, the multi-target line, and the cache line. It ends
    /// with no new line. It holds no diagnostics: print each [`Diagnostic`] on its own.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "files discovered: {}", self.files_discovered)?;
        writeln!(f, "files indexed: {}", self.files_indexed)?;
        writeln!(f, "files skipped: {}", self.files_skipped)?;
        writeln!(f, "files shadowed: {}", self.files_shadowed)?;
        writeln!(f, "declarations: {}", self.declarations)?;
        writeln!(f, "occurrences: {}", self.occurrences)?;
        writeln!(f, "references resolved: {}", self.references_resolved)?;
        writeln!(f, "references external: {}", self.references_external)?;
        writeln!(f, "references unresolved: {}", self.references_unresolved)?;
        writeln!(f, "references ambiguous: {}", self.references_ambiguous)?;
        writeln!(f, "references union: {}", self.references_union)?;
        write!(f, "references bounded: {}", self.references_bounded)?;
        let m = &self.multi_target;
        write!(
            f,
            "\nmulti-target: raw {} -> shadow-filtered {}, pack-refused {}, nearest-binding {}, alias-collapsed {}, builtin-shadow {}, same-symbol {}, ambiguous {}, unresolved {}, bounded {}",
            m.raw,
            m.shadow_filtered,
            m.pack_refused,
            m.nearest_binding,
            m.alias_collapsed,
            m.builtin_shadow,
            m.same_symbol,
            m.ambiguous,
            m.unresolved,
            m.bounded
        )?;
        let b = &self.bounded_by_kind;
        write!(
            f,
            "\nbounded by kind: work {}, queue-length {}, arena-cells {}, failed {}",
            b.work, b.queue_length, b.arena_cells, b.failed
        )?;
        for (reason, n) in &self.unresolved_reasons {
            write!(f, "\nunresolved {reason}: {n}")?;
        }
        for (kind, n) in &self.unjoined_end_kinds {
            write!(f, "\nunjoined end {kind}: {n}")?;
        }
        if self.graph_cache_enabled {
            write!(
                f,
                "\nfile graphs: {} cached, {} built",
                self.graph_cache_hits, self.graph_cache_misses
            )?;
        }
        if !self.memo_runs.is_empty() {
            write!(
                f,
                "\nresolve memo: {} references reused, {} searched",
                self.memo_reused(),
                self.memo_searched()
            )?;
        }
        if self.root_reuse_enabled {
            write!(
                f,
                "\nroots: {} reused, {} indexed",
                self.root_reuse_hits(),
                self.root_reuse_misses()
            )?;
            for root in &self.root_reuse {
                let outcome = if root.reused { "reused" } else { "indexed" };
                write!(f, "\nroot {}: {outcome}", root.shard)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn display_prints_the_summary_lines() {
        let mut report = IndexReport {
            files_discovered: 3,
            references_bounded: 2,
            ..IndexReport::default()
        };
        report.unresolved_reasons.insert("no-definition", 4);
        let text = report.to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "files discovered: 3");
        assert_eq!(lines[10], "references union: 0");
        assert_eq!(lines[11], "references bounded: 2");
        assert!(lines[12].starts_with("multi-target: raw 0 -> shadow-filtered 0"));
        assert!(lines[13].starts_with("bounded by kind: work 0"));
        assert_eq!(lines[14], "unresolved no-definition: 4");
        assert!(!text.contains("file graphs"));
        assert!(!text.ends_with('\n'));
        report.graph_cache_enabled = true;
        report.graph_cache_hits = 1;
        assert!(
            report
                .to_string()
                .ends_with("file graphs: 1 cached, 0 built")
        );
    }
}
