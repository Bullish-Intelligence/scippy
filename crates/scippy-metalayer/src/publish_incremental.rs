//! The incremental publish: rewrite the rows of the files that changed.
//!
//! A full publish deletes every fact row and inserts all of them again. An incremental publish
//! reads the digest of each stored file, and it deletes and inserts the rows of the files whose
//! digest differs, of the files that are new, and of the files that are gone. The result equals
//! the result of a full publish of the same snapshot, except for the row ids.
//!
//! The digest of a file covers all that the snapshot says about the file: its file row, its
//! document, its references, and its edges. A reference holds its resolved target by name, so a
//! change in file B that moves a reference of file A shows in the digest of A. The digest does
//! not need the content hash to find it, and it holds the content hash anyway.
//!
//! Three kinds of data span files, and the incremental publish rewrites them by their own rule.
//!
//! - The global symbols. A symbol row is global, and one of its fields (the declaring file, the
//!   kind, and the display name) follows from the first declaration in the order of the paths.
//!   The publish computes the whole set of global symbols from the snapshot, and it compares the
//!   set with the stored rows. It inserts, updates, and deletes symbol rows by name, so the
//!   symbol id of a symbol that stays does not change, and the unchanged files keep their keys.
//! - The diagnostics, the support files, and the roots. Each one is small and has no file. The
//!   publish rewrites them in full.
//! - The relation `file_reference`. The rows of one file follow from the rows of that file, so
//!   the publish derives them for the rewritten files only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{Transaction, params};
use scippy_core::{
    AnalysisDocument, AnalysisEdge, AnalysisReference, AnalysisSnapshot, ReferenceOutcome,
    ScippyError, StageLog,
};
use sha2::{Digest, Sha256};

use crate::publish::{
    FileRow, Symbols, derive_file_reference, insert_declared_symbols, insert_diagnostics,
    insert_edges, insert_file, insert_lost_input, insert_occurrences_and_edges, insert_references,
    insert_root_members, insert_sites, insert_support_inputs, scip_local, sha256_hex,
};
use crate::publish_key::Fields;
use crate::schema::{SCHEMA_VERSION, storage};

/// The version of the file digest. Change it when the digest input changes.
const FILE_DIGEST_VERSION: u32 = 1;

/// A publish that rewrites more files than this, and more than a third of all files, runs in
/// full. A full publish drops the indexes and builds them again, which costs less for a large
/// change.
const MAX_SMALL_CHANGE: usize = 16;

// Whether the last publish on this thread ran incrementally. Tests read it.
#[cfg(test)]
thread_local! {
    pub(crate) static LAST_INCREMENTAL: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// The references and edges of a snapshot, by the path of their file.
pub(crate) struct Grouped<'a> {
    references: HashMap<&'a str, Vec<&'a AnalysisReference>>,
    edges: HashMap<&'a str, Vec<&'a AnalysisEdge>>,
}

/// Group the references and the edges by file. Fail on a fact in a path that has no file row.
pub(crate) fn group_facts<'a>(
    s: &'a AnalysisSnapshot,
    rows: &BTreeMap<&'a str, FileRow<'a>>,
) -> Result<Grouped<'a>, ScippyError> {
    let mut references: HashMap<&str, Vec<&AnalysisReference>> = HashMap::new();
    for r in &s.references {
        if !rows.contains_key(r.path.as_str()) {
            return Err(ScippyError::Storage(format!(
                "a reference lies in {:?}, which is not a document",
                r.path
            )));
        }
        references.entry(r.path.as_str()).or_default().push(r);
    }
    let mut edges: HashMap<&str, Vec<&AnalysisEdge>> = HashMap::new();
    for e in &s.edges {
        if !rows.contains_key(e.path.as_str()) {
            return Err(ScippyError::Storage(format!(
                "an edge lies in {:?}, which is not a file",
                e.path
            )));
        }
        edges.entry(e.path.as_str()).or_default().push(e);
    }
    Ok(Grouped { references, edges })
}

/// The most threads that hash the files.
const MAX_THREADS: usize = 8;

/// Map `each` over `items` on up to `MAX_THREADS` threads. The result keeps the order of the
/// items.
fn par_map<T: Sync, R: Send>(items: &[T], each: impl Fn(&T) -> R + Sync) -> Vec<R> {
    const CHUNK: usize = 64;
    let chunks: Vec<&[T]> = items.chunks(CHUNK).collect();
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_THREADS)
        .min(chunks.len());
    if threads <= 1 {
        return items.iter().map(&each).collect();
    }
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, Vec<R>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(chunk) = chunks.get(index) else {
                            break out;
                        };
                        out.push((index, chunk.iter().map(&each).collect::<Vec<R>>()));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("a hashing thread panicked"))
            .collect()
    });
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().flat_map(|(_, part)| part).collect()
}

/// The digest of each file: a lowercase hex SHA-256 over all that the snapshot says about the
/// file.
pub(crate) fn file_digests<'a>(
    rows: &BTreeMap<&'a str, FileRow<'a>>,
    documents: &[&AnalysisDocument],
    grouped: &Grouped<'a>,
) -> HashMap<&'a str, String> {
    let mut by_path: HashMap<&str, Vec<&AnalysisDocument>> = HashMap::new();
    for d in documents {
        by_path.entry(d.path.as_str()).or_default().push(d);
    }
    let entries: Vec<(&&str, &FileRow<'_>)> = rows.iter().collect();
    let digests = par_map(&entries, |(path, row)| {
        let mut f = Fields(Sha256::new());
        f.number(u64::from(FILE_DIGEST_VERSION));
        f.number(SCHEMA_VERSION as u64);
        f.text(path);
        f.maybe(row.pack);
        f.maybe(row.language);
        f.text(row.status);
        f.maybe(row.reason);
        f.maybe(row.sha256);
        f.maybe(row.size.map(|n| n.to_string()).as_deref());
        f.maybe(row.real_path);
        f.flag(row.stale);
        let docs = by_path.get(**path).map_or(&[][..], Vec::as_slice);
        f.number(docs.len() as u64);
        for d in docs {
            f.document(d);
        }
        let references = grouped
            .references
            .get(**path)
            .map_or(&[][..], Vec::as_slice);
        f.number(references.len() as u64);
        for r in references {
            f.reference(r);
        }
        let edges = grouped.edges.get(**path).map_or(&[][..], Vec::as_slice);
        f.number(edges.len() as u64);
        for e in edges {
            f.edge(e);
        }
        sha256_hex(&f.0.finalize())
    });
    rows.keys().copied().zip(digests).collect()
}

/// What an incremental publish rewrites.
pub(crate) struct Plan<'a> {
    /// The files of the previous revision whose digest differs: path and row id.
    changed: Vec<(&'a str, i64)>,
    /// The files that the previous revision does not have.
    added: Vec<&'a str>,
    /// The row ids of the files that the run no longer has.
    removed: Vec<i64>,
    /// The files that stay as they are: path and row id.
    unchanged: Vec<(&'a str, i64)>,
}

/// Decide whether the stored revision allows an incremental publish, and which files change.
/// Return `None` for a full publish: no previous revision, another tool version, or a large
/// change.
pub(crate) fn plan_incremental<'a>(
    tx: &Transaction<'_>,
    s: &AnalysisSnapshot,
    rows: &BTreeMap<&'a str, FileRow<'a>>,
    digests: &HashMap<&'a str, String>,
) -> Result<Option<Plan<'a>>, ScippyError> {
    let stored_tool: Option<String> = tx
        .query_row(
            "SELECT tool_version FROM revision ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })
        .map_err(storage)?;
    // Another tool version can write other rows for the same snapshot. Write all of them.
    if stored_tool.as_deref() != Some(s.tool_version.as_str()) {
        return Ok(None);
    }
    let mut st = tx
        .prepare("SELECT id, path, digest FROM file")
        .map_err(storage)?;
    let stored = st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(st);
    let stored_count = stored.len();
    let mut by_path: HashMap<String, (i64, String)> = stored
        .into_iter()
        .map(|(id, path, digest)| (path, (id, digest)))
        .collect();
    let mut plan = Plan {
        changed: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        unchanged: Vec::new(),
    };
    for path in rows.keys().copied() {
        match by_path.remove(path) {
            Some((id, digest)) if digest == digests[path] => plan.unchanged.push((path, id)),
            Some((id, _)) => plan.changed.push((path, id)),
            None => plan.added.push(path),
        }
    }
    plan.removed = by_path.into_values().map(|(id, _)| id).collect();
    let dirty = plan.changed.len() + plan.added.len() + plan.removed.len();
    let total = stored_count.max(rows.len());
    if dirty > MAX_SMALL_CHANGE && dirty * 3 > total {
        return Ok(None);
    }
    Ok(Some(plan))
}

/// A global symbol as the snapshot gives it.
struct Wanted<'a> {
    /// The path of the first document that declares the symbol. `None` for an external symbol
    /// and for a symbol that only facts name.
    owner: Option<&'a str>,
    kind: &'a str,
    display_name: &'a str,
}

/// The global symbols of the snapshot, as a full publish writes them: the symbols that the
/// documents declare (the first one wins), the external symbols, and the symbols that only
/// facts name.
fn wanted_symbols<'a>(
    s: &'a AnalysisSnapshot,
    documents: &[&'a AnalysisDocument],
) -> Result<HashMap<&'a str, Wanted<'a>>, ScippyError> {
    let mut wanted: HashMap<&str, Wanted<'_>> = HashMap::new();
    for d in documents {
        for info in &d.symbols {
            if !scip_local(&info.symbol) {
                wanted.entry(info.symbol.as_str()).or_insert(Wanted {
                    owner: Some(d.path.as_str()),
                    kind: &info.kind,
                    display_name: &info.display_name,
                });
            }
        }
    }
    for info in &s.external_symbols {
        if scip_local(&info.symbol) {
            return Err(ScippyError::Storage(format!(
                "the external symbol {:?} is local",
                info.symbol
            )));
        }
        wanted.entry(info.symbol.as_str()).or_insert(Wanted {
            owner: None,
            kind: &info.kind,
            display_name: &info.display_name,
        });
    }
    let mut mention = |symbol: &'a str| {
        if !scip_local(symbol) && !wanted.contains_key(symbol) {
            wanted.insert(
                symbol,
                Wanted {
                    owner: None,
                    kind: "Unspecified",
                    display_name: "",
                },
            );
        }
    };
    for d in documents {
        for site in &d.sites {
            mention(&site.symbol);
        }
        for occurrence in &d.occurrences {
            mention(&occurrence.symbol);
        }
        for info in &d.symbols {
            for target in info.implements.iter().chain(&info.references) {
                mention(target);
            }
        }
    }
    for r in &s.references {
        match &r.outcome {
            ReferenceOutcome::Resolved { target, .. } => mention(target),
            ReferenceOutcome::Ambiguous { candidates, .. } => {
                candidates.iter().for_each(|c| mention(c))
            }
            ReferenceOutcome::Unresolved { .. } | ReferenceOutcome::Bounded { .. } => {}
        }
    }
    for e in &s.edges {
        if let Some(source) = &e.source {
            mention(source);
        }
    }
    Ok(wanted)
}

/// A stored global symbol: id, declaring file, kind, display name.
type Stored = (i64, Option<i64>, String, String);

/// Make the global symbol rows equal to the wanted set. Insert, update, and delete by name.
/// Return the symbols with the id of each global symbol.
fn sync_global_symbols(
    tx: &Transaction<'_>,
    wanted: &HashMap<&str, Wanted<'_>>,
    files: &HashMap<&str, i64>,
) -> Result<Symbols, ScippyError> {
    let mut st = tx
        .prepare("SELECT id, symbol, file_id, kind, display_name FROM symbol WHERE local = 0")
        .map_err(storage)?;
    let mut stored: HashMap<String, Stored> = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                (r.get(0)?, r.get(2)?, r.get(3)?, r.get(4)?),
            ))
        })
        .map_err(storage)?
        .collect::<Result<_, _>>()
        .map_err(storage)?;
    drop(st);
    let mut symbols = Symbols {
        ids: HashMap::with_capacity(wanted.len()),
    };
    for (name, want) in wanted {
        let owner = want.owner.map(|path| files[path]);
        let id = match stored.remove(*name) {
            Some((id, file, kind, display_name)) => {
                if file != owner || kind != want.kind || display_name != want.display_name {
                    tx.prepare_cached(
                        "UPDATE symbol SET file_id = ?1, kind = ?2, display_name = ?3 WHERE id = ?4",
                    )
                    .and_then(|mut st| {
                        st.execute(params![owner, want.kind, want.display_name, id])
                    })
                    .map_err(storage)?;
                }
                id
            }
            None => {
                tx.prepare_cached(
                    "INSERT INTO symbol (symbol, local, file_id, kind, display_name)
                     VALUES (?1, 0, ?2, ?3, ?4)",
                )
                .and_then(|mut st| st.execute(params![name, owner, want.kind, want.display_name]))
                .map_err(storage)?;
                tx.last_insert_rowid()
            }
        };
        symbols.ids.insert((None, (*name).to_owned()), id);
    }
    for (id, ..) in stored.into_values() {
        tx.prepare_cached("DELETE FROM symbol WHERE id = ?1")
            .and_then(|mut st| st.execute([id]))
            .map_err(storage)?;
    }
    Ok(symbols)
}

/// Fill the temporary table `changed_file` with the given row ids.
fn set_changed(tx: &Transaction<'_>, ids: impl Iterator<Item = i64>) -> Result<(), ScippyError> {
    tx.execute("DELETE FROM temp.changed_file", [])
        .map_err(storage)?;
    for id in ids {
        tx.prepare_cached("INSERT INTO temp.changed_file (id) VALUES (?1)")
            .and_then(|mut st| st.execute([id]))
            .map_err(storage)?;
    }
    Ok(())
}

/// Rewrite the rows of the changed, added, and removed files. The caller checks the flags and
/// the foreign keys afterward, in the same transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_incremental<'a>(
    tx: &Transaction<'_>,
    s: &'a AnalysisSnapshot,
    rows: &BTreeMap<&'a str, FileRow<'a>>,
    documents: &[&'a AnalysisDocument],
    digests: &HashMap<&'a str, String>,
    grouped: &Grouped<'a>,
    plan: &Plan<'a>,
    stages: &mut StageLog,
) -> Result<(), ScippyError> {
    let mark = stages.start();
    tx.execute_batch(
        "DROP TABLE IF EXISTS temp.changed_file;
         CREATE TEMP TABLE changed_file (id INTEGER PRIMARY KEY);",
    )
    .map_err(storage)?;
    set_changed(
        tx,
        plan.changed
            .iter()
            .map(|(_, id)| *id)
            .chain(plan.removed.iter().copied()),
    )?;
    // The child tables first. A symbol that a file declares as global stays: the symbol sync
    // below decides on it.
    for sql in [
        "DELETE FROM file_reference WHERE file_id IN (SELECT id FROM temp.changed_file)",
        "DELETE FROM site WHERE file_id IN (SELECT id FROM temp.changed_file)",
        "DELETE FROM edge WHERE file_id IN (SELECT id FROM temp.changed_file)",
        "DELETE FROM reference_candidate WHERE reference_id IN
           (SELECT id FROM reference WHERE file_id IN (SELECT id FROM temp.changed_file))",
        "DELETE FROM reference WHERE file_id IN (SELECT id FROM temp.changed_file)",
        "DELETE FROM occurrence WHERE file_id IN (SELECT id FROM temp.changed_file)",
        "DELETE FROM symbol WHERE local = 1 AND file_id IN (SELECT id FROM temp.changed_file)",
        "DELETE FROM diagnostic",
        "DELETE FROM lost_input",
        "DELETE FROM support_input",
        "DELETE FROM root_member",
    ] {
        tx.execute(sql, []).map_err(storage)?;
    }
    stages.add("delta_delete", mark);

    let mark = stages.start();
    let mut files: HashMap<&str, i64> = HashMap::with_capacity(rows.len());
    files.extend(plan.unchanged.iter().copied());
    for (path, id) in &plan.changed {
        let row = &rows[path];
        tx.prepare_cached(
            "UPDATE file SET pack = ?1, language = ?2, status = ?3, reason = ?4, sha256 = ?5,
                             size = ?6, real_path = ?7, stale = ?8, digest = ?9
             WHERE id = ?10",
        )
        .and_then(|mut st| {
            st.execute(params![
                row.pack,
                row.language,
                row.status,
                row.reason,
                row.sha256,
                row.size,
                row.real_path,
                row.stale,
                digests[path],
                id,
            ])
        })
        .map_err(storage)?;
        files.insert(path, *id);
    }
    for path in &plan.added {
        insert_file(tx, path, &rows[path], &digests[path])?;
        files.insert(path, tx.last_insert_rowid());
    }
    let wanted = wanted_symbols(s, documents)?;
    let mut symbols = sync_global_symbols(tx, &wanted, &files)?;
    drop(wanted);
    for id in &plan.removed {
        tx.prepare_cached("DELETE FROM file WHERE id = ?1")
            .and_then(|mut st| st.execute([id]))
            .map_err(storage)?;
    }
    stages.add("delta_symbols", mark);

    let mark = stages.start();
    insert_support_inputs(tx, s)?;
    insert_root_members(tx, s)?;
    let dirty_set: HashSet<&str> = plan
        .added
        .iter()
        .copied()
        .chain(plan.changed.iter().map(|(path, _)| *path))
        .collect();
    let dirty: Vec<&str> = rows
        .keys()
        .copied()
        .filter(|path| dirty_set.contains(path))
        .collect();
    let dirty_documents: Vec<&AnalysisDocument> = documents
        .iter()
        .copied()
        .filter(|d| dirty_set.contains(d.path.as_str()))
        .collect();
    insert_declared_symbols(tx, &dirty_documents, &files, &mut symbols)?;
    insert_sites(tx, &dirty_documents, &files, &mut symbols)?;
    let imports = insert_occurrences_and_edges(tx, &dirty_documents, &files, &mut symbols)?;
    let references: Vec<&AnalysisReference> = dirty
        .iter()
        .flat_map(|path| grouped.references.get(path).into_iter().flatten().copied())
        .collect();
    let located = insert_references(
        tx,
        references.iter().copied(),
        &files,
        &mut symbols,
        &imports,
        references.len(),
    )?;
    let edges = dirty
        .iter()
        .flat_map(|path| grouped.edges.get(path).into_iter().flatten().copied());
    insert_edges(tx, edges, &files, &mut symbols, &located)?;
    insert_diagnostics(tx, s)?;
    insert_lost_input(tx, s)?;
    stages.add("delta_insert", mark);

    let mark = stages.start();
    set_changed(tx, dirty.iter().map(|path| files[path]))?;
    derive_file_reference(tx, true)?;
    tx.execute_batch("DROP TABLE temp.changed_file;")
        .map_err(storage)?;
    stages.add("derive", mark);
    Ok(())
}
