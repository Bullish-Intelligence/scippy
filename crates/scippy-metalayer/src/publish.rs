//! Publish one analysis as one revision.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use scippy_core::{
    AnalysisDocument, AnalysisEdge, AnalysisReference, AnalysisResult, InputLoss, KeptBound,
    LossReason, LossScope, ReferenceKind, ReferenceOutcome, Role, ScippyError,
};
use sha2::{Digest, Sha256};

use crate::identity::{Family, IdSource, IdentityOptions, IdentityStore};
use crate::publish_incremental::{apply_incremental, file_digests, group_facts, plan_incremental};
use crate::publish_key::{KeyContext, publish_key};
use crate::rebind::{
    RebindInput, RebindReport, items_meta_key, orphan_children_of_orphans, rebind, rebind_not_last,
};
use crate::schema::{SCHEMA_VERSION, storage};

/// The version of the digest format. Change it when the digest input changes.
const DIGEST_VERSION: u32 = 2;

/// What the caller asks for.
#[derive(Clone, Copy, Debug, Default)]
pub struct PublishOptions {
    /// The run was strict. The revision records it. [`Strictness::check`](crate::Strictness::check)
    /// decides about input loss before any writer opens. The publish refuses only a request that
    /// no check passed: it returns [`ScippyError::Incomplete`] and writes nothing when this is
    /// set and the result lost input. A revision never holds `strict` with lost input.
    pub record_strict: bool,
    /// Replace the root set of the database when it differs from this run.
    pub replace_root_set: bool,
}

/// The revision that a publish committed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Published {
    pub revision: i64,
    /// The SHA-256 of the SCIP bytes of the same run.
    pub scip_sha256: String,
    /// What the identity rebinding did. `None` when the publish ran without an identity store.
    pub rebind: Option<RebindReport>,
    /// The publish found that the stored revision holds the same facts. It wrote no new
    /// revision. `revision` is then the id of the revision that it kept.
    pub skipped: bool,
}

/// The root set key of a run: the digest of its project root.
pub(crate) fn root_key(s: &AnalysisResult) -> String {
    sha256_hex(s.project_root().as_bytes())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// One row of the `file` table.
pub(crate) struct FileRow<'a> {
    pub(crate) pack: Option<&'a str>,
    pub(crate) language: Option<&'a str>,
    pub(crate) status: &'a str,
    pub(crate) reason: Option<&'a str>,
    pub(crate) sha256: Option<&'a str>,
    pub(crate) size: Option<i64>,
    pub(crate) real_path: Option<&'a str>,
    /// The file on disk differs from the content that the run indexed.
    pub(crate) stale: bool,
}

/// One row of the input manifest, as the digest sees it.
struct ManifestRow<'a> {
    path: &'a str,
    status: &'a str,
    reason: Option<&'a str>,
    sha256: Option<&'a str>,
}

/// The digest of the input of a run: the settings, the manifest, and the support files. It
/// describes an input.
fn input_digest(s: &AnalysisResult, key: &str, manifest: &[ManifestRow<'_>]) -> String {
    let mut text = String::new();
    // Each field has a length prefix, so no field value can imitate a separator.
    let mut field = |value: &str| {
        let _ = writeln!(text, "{}:{value}", value.len());
    };
    field(&DIGEST_VERSION.to_string());
    field(&SCHEMA_VERSION.to_string());
    field(s.tool_version());
    field(key);
    field(s.options());
    for row in manifest {
        field(row.path);
        field(row.status);
        field(row.reason.unwrap_or(""));
        field(row.sha256.unwrap_or(""));
    }
    // The support files follow the manifest. The count keeps them apart from the file rows.
    // A file that did not exist has an empty hash.
    field(&s.support_inputs().len().to_string());
    for input in s.support_inputs() {
        field(&input.path);
        field(input.real_path.as_deref().unwrap_or(""));
        field(input.sha256.as_deref().unwrap_or(""));
    }
    sha256_hex(text.as_bytes())
}

/// The symbols of one publish, by the key that the database enforces.
pub(crate) struct Symbols {
    pub(crate) ids: HashMap<(Option<i64>, String), i64>,
}

impl Symbols {
    /// Add a symbol with its data. The first record of a symbol wins.
    pub(crate) fn insert(
        &mut self,
        tx: &Transaction<'_>,
        file: Option<i64>,
        symbol: &str,
        kind: &str,
        display_name: &str,
    ) -> Result<i64, ScippyError> {
        let local = scip_local(symbol);
        let key = (local.then_some(file).flatten(), symbol.to_owned());
        if let Some(id) = self.ids.get(&key) {
            return Ok(*id);
        }
        if local && file.is_none() {
            return Err(ScippyError::Storage(format!(
                "the local symbol {symbol:?} has no document"
            )));
        }
        tx.prepare_cached(
            "INSERT INTO symbol (symbol, local, file_id, kind, display_name)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .and_then(|mut s| s.execute(params![symbol, local, file, kind, display_name]))
        .map_err(storage)?;
        let id = tx.last_insert_rowid();
        self.ids.insert(key, id);
        Ok(id)
    }

    /// The id of a symbol that a fact names. A symbol that no record declares gets a row with
    /// the kind `Unspecified`, so every fact keeps its target. `file` is the document of the
    /// fact. A global symbol that no document defines is external.
    pub(crate) fn of_fact(
        &mut self,
        tx: &Transaction<'_>,
        file: i64,
        symbol: &str,
    ) -> Result<i64, ScippyError> {
        let local = scip_local(symbol);
        let key = (local.then_some(file), symbol.to_owned());
        if let Some(id) = self.ids.get(&key) {
            return Ok(*id);
        }
        self.insert(tx, local.then_some(file), symbol, "Unspecified", "")
    }
}

pub(crate) fn scip_local(symbol: &str) -> bool {
    symbol.starts_with("local ")
}

/// The files of the previous revision with the digest of its input.
type PreviousFiles = (String, BTreeMap<String, String>);

/// A reference location: the file, the start, and the end.
type Location = (i64, u32, u32);

/// A reference row and its target, by location.
pub(crate) type Located = HashMap<Location, (i64, Option<i64>)>;

/// Publish with foreign key enforcement off, then turn it on again.
///
/// With enforcement on, SQLite deletes each row of a table with a foreign key one by one, and
/// it updates every index. That made a republish of a large database several times slower than
/// the first publish. With enforcement off, `DELETE FROM` empties a table at once. The pragma
/// has no effect inside a transaction, so the switch happens here, outside it. The publish runs
/// `PRAGMA foreign_key_check` before it commits, so the commit still holds only valid keys.
pub(crate) fn publish(
    db: &mut Connection,
    s: &AnalysisResult,
    o: &PublishOptions,
    identity: Option<(&Path, &dyn IdSource)>,
) -> Result<Published, ScippyError> {
    // A revision never holds `strict` with lost input. No caller passed a check that allows it.
    if o.record_strict && !s.input_complete() {
        return Err(ScippyError::Incomplete);
    }
    // The bytes belong to the result. The result encodes them once for every reader.
    let scip = s.scip_bytes()?;
    db.execute_batch("PRAGMA foreign_keys=OFF;")
        .map_err(storage)?;
    // The transaction of `publish_facts` ends before this line, with a commit or a rollback.
    let mut fell_back = false;
    let mut result = publish_facts(db, s, scip, o, identity, true, &mut fell_back);
    if fell_back && result.is_err() {
        // The incremental publish failed on its own rows, before the identity store bound
        // anything. The full publish writes every row again, so it either succeeds or reports
        // the real cause. The failed transaction has rolled back.
        result = publish_facts(db, s, scip, o, identity, false, &mut fell_back);
    }
    let restored = db.execute_batch("PRAGMA foreign_keys=ON;").map_err(storage);
    let published = result?;
    restored?;
    Ok(published)
}

/// Fail on the first row whose foreign key has no parent. The check reads the whole
/// transaction, so it sees the rows of this publish.
pub(crate) fn check_foreign_keys(db: &Connection) -> Result<(), ScippyError> {
    let mut st = db.prepare("PRAGMA foreign_key_check").map_err(storage)?;
    let mut rows = st.query([]).map_err(storage)?;
    if let Some(row) = rows.next().map_err(storage)? {
        let table: String = row.get(0).map_err(storage)?;
        let rowid: Option<i64> = row.get(1).map_err(storage)?;
        let parent: String = row.get(2).map_err(storage)?;
        return Err(ScippyError::Storage(format!(
            "foreign key violation: row {rowid:?} of {table} has no row in {parent}"
        )));
    }
    Ok(())
}

/// Drop every secondary index that the schema declares. Return the statements that create
/// them again, in their original order.
///
/// A bulk insert into a table with indexes updates each index for each row, in the random order
/// of the keys. One build of an index after the insert sorts the keys first. The primary keys
/// and the `UNIQUE` constraints are not indexes of this kind: they stay, and they keep their
/// checks during the insert. A unique index that the insert would violate fails when it is
/// built, and the transaction rolls back.
fn drop_secondary_indexes(tx: &Transaction<'_>) -> Result<Vec<String>, ScippyError> {
    let mut st = tx
        .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY rowid")
        .map_err(storage)?;
    let found = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(storage)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(st);
    for (name, _) in &found {
        tx.execute_batch(&format!("DROP INDEX \"{name}\""))
            .map_err(storage)?;
    }
    Ok(found.into_iter().map(|(_, sql)| sql).collect())
}

/// Build the indexes that `drop_secondary_indexes` dropped.
fn create_indexes(tx: &Transaction<'_>, statements: &[String]) -> Result<(), ScippyError> {
    for sql in statements {
        tx.execute_batch(sql).map_err(storage)?;
    }
    Ok(())
}

/// Publish one snapshot in one transaction. With `incremental`, the publish rewrites only the
/// files whose digest differs from the stored one, when the stored revision allows it. A
/// failure inside the incremental part sets `fell_back`, so the caller can publish in full.
fn publish_facts(
    db: &mut Connection,
    s: &AnalysisResult,
    scip: &[u8],
    o: &PublishOptions,
    identity: Option<(&Path, &dyn IdSource)>,
    incremental: bool,
    fell_back: &mut bool,
) -> Result<Published, ScippyError> {
    let mut stages = scippy_core::StageLog::new();
    let mark = stages.start();
    let key = root_key(s);
    // The key work needs no database, so it runs before the write lock.
    let mut documents: Vec<&AnalysisDocument> = s.documents().iter().collect();
    documents.sort_by(|a, b| a.path.cmp(&b.path));
    let rows = collect_file_rows(s, &documents);
    let grouped = group_facts(s, &rows)?;
    let digests = file_digests(&rows, &documents, &grouped);
    let manifest = manifest_of(&rows);
    let digest = input_digest(s, &key, &manifest);
    let facts_key = publish_key(
        s,
        &KeyContext {
            input_digest: &digest,
            scip,
            documents: &documents,
            strict: o.record_strict,
        },
    );
    stages.add("key", mark);
    let mark = stages.start();
    // An immediate transaction takes the write lock before it reads the revision.
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    stages.add("begin", mark);

    let mark = stages.start();
    check_root_set(&tx, &key, s, o)?;
    let previous = if identity.is_some() {
        read_previous_files(&tx)?
    } else {
        None
    };
    let kept = stored_revision_with_key(&tx, &facts_key)?;
    stages.add("prepare", mark);
    let scip_sha256 = sha256_hex(scip);
    if let Some(revision) = kept {
        // The stored revision holds the facts that this run would write. Keep it, with its
        // `created_at`. The identity store still binds, as it does for an equal digest.
        let mark = stages.start();
        let rebinding = match identity {
            Some((path, ids)) => Some(rebind_identity(s, o, &key, &digest, previous, path, ids)?),
            None => None,
        };
        stages.add("rebind", mark);
        let mark = stages.start();
        tx.commit().map_err(storage)?;
        stages.add("commit", mark);
        stages.print("publish");
        return Ok(Published {
            revision,
            scip_sha256,
            rebind: rebinding,
            skipped: true,
        });
    }
    let revision = next_revision(&tx)?;
    let mark = stages.start();
    let plan = if incremental {
        plan_incremental(&tx, s, &rows, &digests)?
    } else {
        None
    };
    stages.add("plan", mark);
    let applied = plan.is_some();
    #[cfg(test)]
    crate::publish_incremental::LAST_INCREMENTAL.with(|m| m.set(Some(applied)));
    if let Some(plan) = plan {
        // Any failure from here to the check falls back to a full publish.
        if let Err(error) = apply_incremental(
            &tx,
            s,
            &rows,
            &documents,
            &digests,
            &grouped,
            &plan,
            &mut stages,
        ) {
            *fell_back = true;
            return Err(error);
        }
    }
    if !applied {
        let mark = stages.start();
        clear_facts(&tx, s)?;
        stages.add("clear", mark);
        let mark = stages.start();
        let dropped = drop_secondary_indexes(&tx)?;
        insert_support_inputs(&tx, s)?;
        let files = insert_files(&tx, &rows, &digests)?;
        let mut symbols = insert_symbols(&tx, s, &documents, &files)?;
        insert_sites(&tx, &documents, &files, &mut symbols)?;
        let imports = insert_occurrences_and_edges(&tx, &documents, &files, &mut symbols)?;
        let located = insert_references(
            &tx,
            s.references().iter(),
            &files,
            &mut symbols,
            &imports,
            s.references().len(),
        )?;
        insert_edges(&tx, s.edges().iter(), &files, &mut symbols, &located)?;
        insert_diagnostics(&tx, s)?;
        insert_lost_input(&tx, s)?;
        stages.add("inserts", mark);
        let mark = stages.start();
        create_indexes(&tx, &dropped)?;
        stages.add("indexes", mark);
        let mark = stages.start();
        derive_file_reference(&tx, false)?;
        stages.add("derive", mark);
    }
    let mark = stages.start();
    let checked = check_flags(&tx, s).and_then(|flags| {
        insert_revision(
            &tx,
            &RevisionRow {
                revision,
                digest: &digest,
                publish_key: &facts_key,
                tool_version: s.tool_version(),
                input_complete: flags.0,
                analysis_exact: flags.1,
                strict: o.record_strict,
                project_root_only: s.root_mode().is_project_only(),
                roots_links_only: s.root_mode().is_links_only(),
                scip_sha256: &scip_sha256,
                scip_size: scip.len() as i64,
            },
        )?;
        // The identity store locks after the facts store. It commits first. When the facts
        // commit fails, the next publish finds the store bound to this input and binds nothing
        // again.
        check_foreign_keys(&tx)
    });
    if let Err(error) = checked {
        *fell_back |= applied;
        return Err(error);
    }
    stages.add("check", mark);

    let mark = stages.start();
    let rebinding = match identity {
        Some((path, ids)) => Some(rebind_identity(s, o, &key, &digest, previous, path, ids)?),
        None => None,
    };
    stages.add("rebind", mark);
    let mark = stages.start();
    tx.commit().map_err(storage)?;
    stages.add("commit", mark);
    stages.print("publish");
    Ok(Published {
        revision,
        scip_sha256,
        rebind: rebinding,
        skipped: false,
    })
}

/// The id of the newest revision, when its publish key equals `key`.
fn stored_revision_with_key(tx: &Transaction<'_>, key: &str) -> Result<Option<i64>, ScippyError> {
    let newest: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, publish_key FROM revision ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    Ok(newest.filter(|(_, stored)| stored == key).map(|(id, _)| id))
}

/// Check the root set of the database against the run. Add it when the database has none.
fn check_root_set(
    tx: &Transaction<'_>,
    key: &str,
    s: &AnalysisResult,
    o: &PublishOptions,
) -> Result<(), ScippyError> {
    let stored: Option<(String, String)> = tx
        .query_row(
            "SELECT key, project_root FROM root_set WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })
        .map_err(storage)?;
    match stored {
        None => {
            tx.execute(
                "INSERT INTO root_set (id, key, project_root) VALUES (1, ?1, ?2)",
                params![key, s.project_root()],
            )
            .map_err(storage)?;
        }
        Some((stored_key, _)) if stored_key == key => {}
        Some((_, stored_root)) => {
            if !o.replace_root_set {
                return Err(ScippyError::RootSetMismatch {
                    stored: stored_root,
                    requested: s.project_root().into_owned(),
                });
            }
            tx.execute(
                "UPDATE root_set SET key = ?1, project_root = ?2 WHERE id = 1",
                params![key, s.project_root()],
            )
            .map_err(storage)?;
        }
    }
    Ok(())
}

/// The revision id. Never reuse an id: the new id follows the highest id.
fn next_revision(tx: &Transaction<'_>) -> Result<i64, ScippyError> {
    let highest: Option<i64> = tx
        .query_row("SELECT max(id) FROM revision", [], |r| r.get(0))
        .map_err(storage)?;
    highest
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| ScippyError::Storage("revision overflow".into()))
}

/// The files of the previous revision, for the file pairing of the rebinding. They are valid
/// only when that revision is the one that the identity store bound.
fn read_previous_files(tx: &Transaction<'_>) -> Result<Option<PreviousFiles>, ScippyError> {
    let digest: Option<String> = tx
        .query_row(
            "SELECT input_digest FROM revision ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(digest) = digest else {
        return Ok(None);
    };
    let mut st = tx
        .prepare("SELECT path, sha256 FROM file WHERE status = 'indexed' AND sha256 IS NOT NULL")
        .map_err(storage)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(storage)?;
    let files = rows
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(storage)?;
    Ok(Some((digest, files)))
}

/// Replace every fact. Delete the child tables first.
fn clear_facts(tx: &Transaction<'_>, s: &AnalysisResult) -> Result<(), ScippyError> {
    for table in [
        "file_reference",
        "site",
        "edge",
        "reference_candidate",
        "reference",
        "occurrence",
        "diagnostic",
        "lost_input",
        "symbol",
        "file",
        "support_input",
        "root_member",
    ] {
        tx.execute(&format!("DELETE FROM {table}"), [])
            .map_err(storage)?;
    }
    insert_root_members(tx, s)
}

/// The roots of the run. The project root has the empty path.
pub(crate) fn insert_root_members(
    tx: &Transaction<'_>,
    s: &AnalysisResult,
) -> Result<(), ScippyError> {
    for member in std::iter::once("").chain(s.shards().iter().map(String::as_str)) {
        tx.execute(
            "INSERT OR IGNORE INTO root_member (path) VALUES (?1)",
            [member],
        )
        .map_err(storage)?;
    }
    Ok(())
}

/// The file rows. A lost file has a row with its status. A document without a lost record is
/// indexed. A document that has a lost record keeps its facts under the row of the lost file.
pub(crate) fn collect_file_rows<'a>(
    s: &'a AnalysisResult,
    documents: &[&'a AnalysisDocument],
) -> BTreeMap<&'a str, FileRow<'a>> {
    let mut rows: BTreeMap<&str, FileRow<'_>> = BTreeMap::new();
    for lost in s.lost_files() {
        rows.entry(lost.path.as_str()).or_insert(FileRow {
            pack: lost.pack.as_deref(),
            language: None,
            status: lost.status.as_str(),
            reason: Some(lost.reason.as_str()),
            sha256: lost.sha256.as_deref(),
            size: None,
            real_path: lost.real_path.as_deref(),
            stale: false,
        });
    }
    for d in documents {
        let language = (!d.language.is_empty()).then_some(d.language.as_str());
        match rows.get_mut(d.path.as_str()) {
            Some(row) => {
                row.language = language;
                if row.pack.is_none() {
                    row.pack = d.pack.as_deref();
                }
            }
            None => {
                rows.insert(
                    d.path.as_str(),
                    FileRow {
                        pack: d.pack.as_deref(),
                        language,
                        status: "indexed",
                        reason: None,
                        // A stub has no hash and no size.
                        sha256: d.sha256.as_deref(),
                        size: d.sha256.is_some().then_some(d.source.len() as i64),
                        real_path: d.real_path.as_deref(),
                        stale: d.stale,
                    },
                );
            }
        }
    }
    rows
}

pub(crate) fn insert_support_inputs(
    tx: &Transaction<'_>,
    s: &AnalysisResult,
) -> Result<(), ScippyError> {
    for input in s.support_inputs() {
        tx.prepare_cached(
            "INSERT INTO support_input (path, real_path, sha256) VALUES (?1, ?2, ?3)",
        )
        .and_then(|mut st| st.execute(params![input.path, input.real_path, input.sha256]))
        .map_err(storage)?;
    }
    Ok(())
}

/// Insert the file rows. Return the row id of each path.
fn insert_files<'a>(
    tx: &Transaction<'_>,
    rows: &BTreeMap<&'a str, FileRow<'a>>,
    digests: &HashMap<&'a str, String>,
) -> Result<HashMap<&'a str, i64>, ScippyError> {
    let mut files: HashMap<&str, i64> = HashMap::with_capacity(rows.len());
    for (path, row) in rows {
        insert_file(tx, path, row, &digests[path])?;
        files.insert(path, tx.last_insert_rowid());
    }
    Ok(files)
}

/// Insert one file row.
pub(crate) fn insert_file(
    tx: &Transaction<'_>,
    path: &str,
    row: &FileRow<'_>,
    digest: &str,
) -> Result<(), ScippyError> {
    {
        tx.prepare_cached(
            "INSERT INTO file (path, pack, language, status, reason, sha256, size, real_path, stale, digest)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .and_then(|mut st| {
            st.execute(params![
                path,
                row.pack,
                row.language,
                row.status,
                row.reason,
                row.sha256,
                row.size,
                row.real_path,
                row.stale,
                digest,
            ])
        })
        .map_err(storage)?;
    }
    Ok(())
}

/// The input manifest for the digest, in the order of the file rows.
fn manifest_of<'a>(rows: &BTreeMap<&'a str, FileRow<'a>>) -> Vec<ManifestRow<'a>> {
    rows.iter()
        .map(|(path, row)| ManifestRow {
            path,
            status: row.status,
            reason: row.reason,
            sha256: row.sha256,
        })
        .collect()
}

/// The symbols that the documents declare.
pub(crate) fn insert_declared_symbols(
    tx: &Transaction<'_>,
    documents: &[&AnalysisDocument],
    files: &HashMap<&str, i64>,
    symbols: &mut Symbols,
) -> Result<(), ScippyError> {
    for d in documents {
        let file = files[d.path.as_str()];
        for info in &d.symbols {
            symbols.insert(
                tx,
                Some(file),
                &info.symbol,
                info.kind.name(),
                &info.display_name,
            )?;
        }
    }
    Ok(())
}

/// Symbols that the documents declare, then the external symbols.
fn insert_symbols(
    tx: &Transaction<'_>,
    s: &AnalysisResult,
    documents: &[&AnalysisDocument],
    files: &HashMap<&str, i64>,
) -> Result<Symbols, ScippyError> {
    let mut symbols = Symbols {
        ids: HashMap::new(),
    };
    insert_declared_symbols(tx, documents, files, &mut symbols)?;
    for info in s.external_symbols() {
        if scip_local(&info.symbol) {
            return Err(ScippyError::Storage(format!(
                "the external symbol {:?} is local",
                info.symbol
            )));
        }
        symbols.insert(tx, None, &info.symbol, info.kind.name(), &info.display_name)?;
    }
    Ok(symbols)
}

/// The definition sites of each document. A site names its container by index in the sites of
/// its document. The insert runs in two passes, so a container row exists before a site names it.
pub(crate) fn insert_sites(
    tx: &Transaction<'_>,
    documents: &[&AnalysisDocument],
    files: &HashMap<&str, i64>,
    symbols: &mut Symbols,
) -> Result<(), ScippyError> {
    for d in documents {
        let file = files[d.path.as_str()];
        let mut ids = Vec::with_capacity(d.sites.len());
        for site in &d.sites {
            let symbol = symbols.of_fact(tx, file, &site.symbol)?;
            tx.prepare_cached(
                "INSERT INTO site (file_id, symbol_id, kind, name, anchor_start, anchor_end,
                                   start, end, body_start, body_end)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .and_then(|mut st| {
                st.execute(params![
                    file,
                    symbol,
                    site.kind.code(),
                    site.name,
                    site.anchor.0,
                    site.anchor.1,
                    site.extent.0,
                    site.extent.1,
                    site.body.map(|b| b.0),
                    site.body.map(|b| b.1),
                ])
            })
            .map_err(storage)?;
            ids.push(tx.last_insert_rowid());
        }
        for (site, id) in d.sites.iter().zip(&ids) {
            let Some(container) = site.container else {
                continue;
            };
            let container = ids.get(container as usize).ok_or_else(|| {
                ScippyError::Storage(format!(
                    "a site of {:?} names a container that does not exist",
                    d.path
                ))
            })?;
            tx.prepare_cached("UPDATE site SET container_id = ?1 WHERE id = ?2")
                .and_then(|mut st| st.execute(params![container, id]))
                .map_err(storage)?;
        }
    }
    Ok(())
}

/// Occurrences and the edges that the declarations carry. An import occurrence marks the
/// reference at the same span as an import reference. Return the import occurrences.
pub(crate) fn insert_occurrences_and_edges(
    tx: &Transaction<'_>,
    documents: &[&AnalysisDocument],
    files: &HashMap<&str, i64>,
    symbols: &mut Symbols,
) -> Result<HashSet<(i64, u32, u32, i64)>, ScippyError> {
    let mut imports: HashSet<(i64, u32, u32, i64)> = HashSet::new();
    for d in documents {
        let file = files[d.path.as_str()];
        for occurrence in &d.occurrences {
            let symbol = symbols.of_fact(tx, file, &occurrence.symbol)?;
            if occurrence.role == Role::Import {
                imports.insert((file, occurrence.start, occurrence.end, symbol));
            }
            tx.prepare_cached(
                "INSERT OR IGNORE INTO occurrence (file_id, start, end, symbol_id, role)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .and_then(|mut st| {
                st.execute(params![
                    file,
                    occurrence.start,
                    occurrence.end,
                    symbol,
                    occurrence.role.code()
                ])
            })
            .map_err(storage)?;
        }
        let mut seen: HashSet<(&str, i64, i64)> = HashSet::new();
        for info in &d.symbols {
            let source = symbols.of_fact(tx, file, &info.symbol)?;
            for (kind, targets) in [("override", &info.implements), ("alias", &info.references)] {
                for target in targets {
                    let target = symbols.of_fact(tx, file, target)?;
                    if !seen.insert((kind, source, target)) {
                        continue;
                    }
                    tx.prepare_cached(
                        "INSERT INTO edge (kind, file_id, source_id, target_id) VALUES (?1, ?2, ?3, ?4)",
                    )
                    .and_then(|mut st| st.execute(params![kind, file, source, target]))
                    .map_err(storage)?;
                }
            }
        }
    }
    Ok(imports)
}

/// References, the candidates of the ambiguous ones, and the import edges. Return a map from
/// a reference location to its row and its target.
pub(crate) fn insert_references<'r>(
    tx: &Transaction<'_>,
    references: impl Iterator<Item = &'r AnalysisReference>,
    files: &HashMap<&str, i64>,
    symbols: &mut Symbols,
    imports: &HashSet<(i64, u32, u32, i64)>,
    count: usize,
) -> Result<Located, ScippyError> {
    let mut located: Located = HashMap::with_capacity(count);
    for r in references {
        let file = *files.get(r.path.as_str()).ok_or_else(|| {
            ScippyError::Storage(format!(
                "a reference lies in {:?}, which is not a document",
                r.path
            ))
        })?;
        let (outcome, target, reason, limited, ambiguity, unordered) = match &r.outcome {
            ReferenceOutcome::Resolved { target, limit } => (
                "resolved",
                Some(symbols.of_fact(tx, file, target)?),
                None,
                limit.map(KeptBound::code),
                None,
                false,
            ),
            ReferenceOutcome::Ambiguous {
                kind, unordered, ..
            } => ("ambiguous", None, None, None, Some(kind.code()), *unordered),
            ReferenceOutcome::Unresolved { reason } => {
                ("unresolved", None, Some(reason.as_str()), None, None, false)
            }
            ReferenceOutcome::Bounded { bound } => {
                ("bounded", None, Some(bound.code()), None, None, false)
            }
        };
        tx.prepare_cached(
            "INSERT INTO reference
               (file_id, start, end, kind, outcome, target_id, reason, limited, ambiguity, unordered)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .and_then(|mut st| {
            st.execute(params![
                file,
                r.start,
                r.end,
                r.kind.map(ReferenceKind::code),
                outcome,
                target,
                reason,
                limited,
                ambiguity,
                unordered
            ])
        })
        .map_err(storage)?;
        let id = tx.last_insert_rowid();
        located.insert((file, r.start, r.end), (id, target));
        if let Some(target) = target
            && imports.contains(&(file, r.start, r.end, target))
        {
            tx.prepare_cached(
                "INSERT INTO edge (kind, file_id, target_id, start, end, reference_id)
                     VALUES ('import', ?1, ?2, ?3, ?4, ?5)",
            )
            .and_then(|mut st| st.execute(params![file, target, r.start, r.end, id]))
            .map_err(storage)?;
        }
        if let ReferenceOutcome::Ambiguous { candidates, .. } = &r.outcome {
            let mut sorted: Vec<&String> = candidates.iter().collect();
            sorted.sort();
            sorted.dedup();
            for (ordinal, candidate) in sorted.into_iter().enumerate() {
                let symbol = symbols.of_fact(tx, file, candidate)?;
                tx.prepare_cached(
                    "INSERT INTO reference_candidate (reference_id, ordinal, symbol_id) VALUES (?1, ?2, ?3)",
                )
                .and_then(|mut st| st.execute(params![id, ordinal as i64, symbol]))
                .map_err(storage)?;
            }
        }
    }
    Ok(located)
}

/// The edges that the run gave: inheritance, links, and embeds. An edge names its references
/// by location.
pub(crate) fn insert_edges<'e>(
    tx: &Transaction<'_>,
    edges: impl Iterator<Item = &'e AnalysisEdge>,
    files: &HashMap<&str, i64>,
    symbols: &mut Symbols,
    located: &Located,
) -> Result<(), ScippyError> {
    for e in edges {
        let file = *files.get(e.path.as_str()).ok_or_else(|| {
            ScippyError::Storage(format!("an edge lies in {:?}, which is not a file", e.path))
        })?;
        let find = |span: Option<(u32, u32)>| -> Result<Option<(i64, Option<i64>)>, ScippyError> {
            span.map(|(start, end)| {
                located.get(&(file, start, end)).copied().ok_or_else(|| {
                    ScippyError::Storage(format!(
                        "an edge in {:?} names a reference at {start}..{end}, which does not exist",
                        e.path
                    ))
                })
            })
            .transpose()
        };
        let reference = find(e.reference_span)?;
        let anchor = find(e.anchor_span)?;
        let source = e
            .source
            .as_deref()
            .map(|symbol| symbols.of_fact(tx, file, symbol))
            .transpose()?;
        tx.prepare_cached(
            "INSERT INTO edge (kind, file_id, source_id, target_id, start, end, reference_id,
                               anchor_reference_id, link_kind, label, state, anchor_state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .and_then(|mut st| {
            st.execute(params![
                e.kind,
                file,
                source,
                reference.and_then(|r| r.1),
                e.span.0,
                e.span.1,
                reference.map(|r| r.0),
                anchor.map(|a| a.0),
                e.link_kind,
                e.label,
                e.state,
                e.anchor_state,
            ])
        })
        .map_err(storage)?;
    }
    Ok(())
}

pub(crate) fn insert_diagnostics(
    tx: &Transaction<'_>,
    s: &AnalysisResult,
) -> Result<(), ScippyError> {
    for d in s.diagnostics() {
        tx.prepare_cached(
            "INSERT INTO diagnostic (severity, stage, code, message, path, start, end)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .and_then(|mut st| {
            st.execute(params![
                d.severity.code().to_lowercase(),
                d.stage.code().to_lowercase(),
                d.code,
                d.message,
                d.file,
                d.range.map(|r| r.0),
                d.range.map(|r| r.1),
            ])
        })
        .map_err(storage)?;
    }
    Ok(())
}

/// Write the losses of the run. The table holds nothing else: it is the source of
/// `input_complete`.
pub(crate) fn insert_lost_input(
    tx: &Transaction<'_>,
    s: &AnalysisResult,
) -> Result<(), ScippyError> {
    for loss in s.lost_input() {
        tx.prepare_cached("INSERT INTO lost_input (scope, path, reason) VALUES (?1, ?2, ?3)")
            .and_then(|mut st| {
                let (scope, path) = match &loss.scope {
                    LossScope::Path(path) => ("path", Some(path.as_str())),
                    LossScope::Run => ("run", None),
                };
                st.execute(params![scope, path, loss.reason.code()])
            })
            .map_err(storage)?;
    }
    Ok(())
}

/// The relation. It follows from the facts in the same transaction. With `scope`, it derives
/// the rows of the files in the temporary table `changed_file` only. The rows of one file
/// follow from the rows of that file and from the `local` flag of the symbols that they name,
/// and the flag follows from the name of a symbol.
pub(crate) fn derive_file_reference(tx: &Transaction<'_>, scope: bool) -> Result<(), ScippyError> {
    let (edge_scope, reference_scope) = if scope {
        (
            "AND file_id IN (SELECT id FROM temp.changed_file)",
            "AND r.file_id IN (SELECT id FROM temp.changed_file)",
        )
    } else {
        ("", "")
    };
    // The query reads the same facts as the view `support`, and it gives the same rows. The view
    // asks for each reference whether an edge of a kind names it. That costs four index lookups
    // for each of the references. This query finds the link and embed edges once, in a small
    // temporary table. A test compares the rows with the rows that the view gives.
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE support_edge (rid INTEGER PRIMARY KEY, kind TEXT NOT NULL) WITHOUT ROWID;
         INSERT INTO support_edge
           SELECT rid, max(kind) FROM (
             SELECT reference_id AS rid, kind FROM edge
               WHERE kind IN ('link','embed') AND reference_id IS NOT NULL {edge_scope}
             UNION ALL
             SELECT anchor_reference_id, kind FROM edge
               WHERE kind IN ('link','embed') AND anchor_reference_id IS NOT NULL {edge_scope})
           GROUP BY rid;"
    ))
    .map_err(storage)?;
    tx.execute(
        &format!(
        "INSERT INTO file_reference (file_id, target_id, kind, supports, limited)
         SELECT r.file_id, r.target_id,
           CASE WHEN e.kind IS NOT NULL THEN e.kind
                WHEN EXISTS (SELECT 1 FROM occurrence o WHERE o.file_id = r.file_id AND o.start = r.start
                             AND o.end = r.end AND o.symbol_id = r.target_id AND o.role = 'import') THEN 'import'
                ELSE 'use' END AS support_kind,
           count(*), count(r.limited)
         FROM reference r JOIN symbol t ON t.id = r.target_id
         LEFT JOIN support_edge e ON e.rid = r.id
         WHERE r.outcome = 'resolved' AND t.local = 0 {reference_scope}
           AND NOT EXISTS (SELECT 1 FROM occurrence o WHERE o.file_id = r.file_id AND o.start = r.start
                           AND o.end = r.end AND o.symbol_id = r.target_id AND o.role = 'definition')
         GROUP BY r.file_id, r.target_id, support_kind"
        ),
        [],
    )
    .map_err(storage)?;
    tx.execute_batch("DROP TABLE support_edge;")
        .map_err(storage)?;
    Ok(())
}

/// The flags follow from the rows. A snapshot that disagrees is a bug in the caller. Return
/// `input_complete` and `analysis_exact`. The completeness comes from the stored losses and the
/// one completeness function of the core.
fn check_flags(tx: &Transaction<'_>, s: &AnalysisResult) -> Result<(bool, bool), ScippyError> {
    let input_complete = scippy_core::input_complete(&read_lost_input(tx)?);
    let analysis_exact: bool = tx
        .query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM reference
               WHERE outcome = 'bounded' OR limited IS NOT NULL OR unordered = 1)",
            [],
            |r| r.get(0),
        )
        .map_err(storage)?;
    if input_complete != s.input_complete() || analysis_exact != s.analysis_exact() {
        return Err(ScippyError::Storage(format!(
            "the snapshot flags disagree with its rows: input_complete {} and analysis_exact {} in the snapshot, {input_complete} and {analysis_exact} in the rows",
            s.input_complete(),
            s.analysis_exact()
        )));
    }
    Ok((input_complete, analysis_exact))
}

/// The losses in the `lost_input` table, in row order.
pub(crate) fn read_lost_input(conn: &Connection) -> Result<Vec<InputLoss>, ScippyError> {
    let mut statement = conn
        .prepare("SELECT path, reason FROM lost_input ORDER BY id")
        .map_err(storage)?;
    let rows = statement
        .query_map([], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(storage)?;
    let mut losses = Vec::new();
    for row in rows {
        let (path, reason) = row.map_err(storage)?;
        let reason = LossReason::from_code(&reason).ok_or_else(|| {
            ScippyError::Storage(format!("unknown loss reason {reason:?} in the database"))
        })?;
        losses.push(match path {
            Some(path) => InputLoss::at_text(&path, reason),
            None => InputLoss::run(reason),
        });
    }
    Ok(losses)
}

/// The values of the revision row.
struct RevisionRow<'a> {
    revision: i64,
    digest: &'a str,
    publish_key: &'a str,
    tool_version: &'a str,
    input_complete: bool,
    analysis_exact: bool,
    strict: bool,
    project_root_only: bool,
    roots_links_only: bool,
    scip_sha256: &'a str,
    scip_size: i64,
}

/// Insert the revision row. Older revisions go.
fn insert_revision(tx: &Transaction<'_>, row: &RevisionRow<'_>) -> Result<(), ScippyError> {
    tx.execute(
        "INSERT INTO revision (id, input_digest, publish_key, tool_version, position_encoding,
                               input_complete, analysis_exact, strict, project_root_only,
                               roots_links_only, scip_sha256, scip_size)
         VALUES (?1, ?2, ?11, ?3, 'utf8-byte', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            row.revision,
            row.digest,
            row.tool_version,
            row.input_complete,
            row.analysis_exact,
            row.strict,
            row.project_root_only,
            row.roots_links_only,
            row.scip_sha256,
            row.scip_size,
            row.publish_key,
        ],
    )
    .map_err(storage)?;
    tx.execute("DELETE FROM revision WHERE id < ?1", [row.revision])
        .map_err(storage)?;
    Ok(())
}

/// Rebind the identity store to this run. The store commits its own transactions before the
/// caller commits the facts.
fn rebind_identity(
    s: &AnalysisResult,
    o: &PublishOptions,
    key: &str,
    digest: &str,
    previous: Option<PreviousFiles>,
    path: &Path,
    ids: &dyn IdSource,
) -> Result<RebindReport, ScippyError> {
    let options = IdentityOptions {
        root_key: Some(key.to_owned()),
        replace_root_set: o.replace_root_set,
    };
    let mut store = IdentityStore::open(path, &options)?;
    let bound = store.bound_input_digest()?;
    let old_files = previous
        .filter(|(old, _)| bound.as_deref() == Some(old))
        .map(|(_, files)| files);
    let input = RebindInput::from_snapshot(s, digest, old_files);
    let notes = RebindInput::notes_from_snapshot(s, digest);
    // The input digest does not cover the package version, which is in each symbol.
    // The items digest does, so a version-only bump rebinds.
    let same = bound.as_deref() == Some(digest)
        && [&input, &notes].iter().all(|input| {
            store
                .meta(items_meta_key(input.family))
                .ok()
                .flatten()
                .as_deref()
                == Some(input.items_digest().as_str())
        });
    if same {
        orphan_children_of_orphans(&mut store, Family::Code, digest)?;
        orphan_children_of_orphans(&mut store, Family::Note, digest)?;
        return Ok(RebindReport {
            skipped: true,
            ..RebindReport::default()
        });
    }
    // Two commits, code then notes. `bound_input_digest` tells a reader that every
    // family is bound to this input. The notes commit is the last one, so it sets
    // the digest in the same transaction that binds the notes. A stop after the
    // code commit leaves the old digest: the next publish then binds again.
    let mut report = rebind_not_last(&mut store, &input, ids)?;
    report.merge(rebind(&mut store, &notes, ids)?);
    Ok(report)
}
