//! Read one revision in one transaction.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use rusqlite::{OptionalExtension, Row, Transaction, params};
use scippy_core::{Candidates, ScippyError};

use crate::publish::sha256_hex;
use crate::records::{
    DiagnosticRecord, EdgeKind, EdgeRecord, FileRecord, FileStatus, InputRecord, OccurrenceRecord,
    OccurrenceRole, OutcomeKind, ReferenceQuery, ReferenceRecord, RelationKind, RevisionInfo,
    RootSetInfo, SiteRecord, Source, StoredOutcome, SupportRecord, SymbolRef, parse_ambiguity,
    parse_bound, parse_kept_bound, parse_reference_kind,
};
use crate::schema::storage;

/// A read transaction. Every method reads the revision that [`crate::Metalayer::view`] pinned.
pub struct View<'a> {
    pub(crate) tx: Transaction<'a>,
    revision: RevisionInfo,
}

/// The columns of a symbol and of the file that holds it, when the symbol is local.
const SYMBOL_COLUMNS: &str = "{s}.symbol, {s}.local, {sf}.path";

pub(crate) fn symbol_columns(symbol: &str, file: &str) -> String {
    SYMBOL_COLUMNS.replace("{s}", symbol).replace("{sf}", file)
}

/// Read a symbol from three columns that start at `at`: the string, the local flag, and the path.
pub(crate) fn symbol_at(row: &Row<'_>, at: usize) -> rusqlite::Result<SymbolRef> {
    let local: bool = row.get(at + 1)?;
    Ok(SymbolRef {
        symbol: row.get(at)?,
        file: if local { row.get(at + 2)? } else { None },
    })
}

pub(crate) fn optional_symbol_at(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<SymbolRef>> {
    let symbol: Option<String> = row.get(at)?;
    match symbol {
        None => Ok(None),
        Some(_) => symbol_at(row, at).map(Some),
    }
}

fn span(start: u32, end: u32) -> (u32, u32) {
    (start, end)
}

impl<'a> View<'a> {
    pub(crate) fn begin(tx: Transaction<'a>) -> Result<Option<Self>, ScippyError> {
        let revision = tx
            .query_row(
                "SELECT id, input_digest, tool_version, input_complete, analysis_exact,
                        strict, scip_sha256, created_at, scip_size, position_encoding,
                        project_root_only, roots_links_only
                 FROM revision ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok(RevisionInfo {
                        id: r.get(0)?,
                        input_digest: r.get(1)?,
                        tool_version: r.get(2)?,
                        input_complete: r.get(3)?,
                        analysis_exact: r.get(4)?,
                        strict: r.get(5)?,
                        scip_sha256: r.get(6)?,
                        created_at: r.get(7)?,
                        scip_size: r.get(8)?,
                        position_encoding: r.get(9)?,
                        project_root_only: r.get(10)?,
                        roots_links_only: r.get(11)?,
                    })
                },
            )
            .optional()
            .map_err(storage)?;
        Ok(revision.map(|revision| Self { tx, revision }))
    }

    /// The revision that this view reads.
    pub fn revision(&self) -> &RevisionInfo {
        &self.revision
    }

    pub fn root_set(&self) -> Result<RootSetInfo, ScippyError> {
        let (key, project_root) = self
            .tx
            .query_row(
                "SELECT key, project_root FROM root_set WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(storage)?;
        let mut statement = self
            .tx
            .prepare("SELECT path FROM root_member WHERE path <> '' ORDER BY path")
            .map_err(storage)?;
        let shards = statement
            .query_map([], |r| r.get(0))
            .map_err(storage)?
            .collect::<Result<Vec<String>, _>>()
            .map_err(storage)?;
        Ok(RootSetInfo {
            key,
            project_root,
            shards,
        })
    }

    /// The input that the run lost, in row order. `input_complete` is true when it is empty.
    pub fn lost_input(&self) -> Result<Vec<scippy_core::InputLoss>, ScippyError> {
        crate::publish::read_lost_input(&self.tx)
    }

    /// The support files that the run read, sorted by path. They are part of the input, and no
    /// `file` row holds them.
    pub fn support_inputs(&self) -> Result<Vec<InputRecord>, ScippyError> {
        let mut statement = self
            .tx
            .prepare("SELECT path, real_path, sha256 FROM support_input ORDER BY path")
            .map_err(storage)?;
        statement
            .query_map([], |r| {
                Ok(InputRecord {
                    path: r.get(0)?,
                    real_path: r.get(1)?,
                    sha256: r.get(2)?,
                })
            })
            .map_err(storage)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage)
    }

    /// The files of the input manifest, sorted by path.
    pub fn files(&self, status: Option<FileStatus>) -> Result<Vec<FileRecord>, ScippyError> {
        self.files_where(status, None)
    }

    /// The files of the input manifest that match the status and the path, sorted by path.
    pub(crate) fn files_where(
        &self,
        status: Option<FileStatus>,
        path: Option<&str>,
    ) -> Result<Vec<FileRecord>, ScippyError> {
        let mut statement = self
            .tx
            .prepare(
                "SELECT path, status, reason, pack, sha256, size, stale, language, real_path
                 FROM file
                 WHERE (?1 IS NULL OR status = ?1) AND (?2 IS NULL OR path = ?2) ORDER BY path",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![status.map(FileStatus::as_str), path], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, Option<u64>>(5)?,
                    r.get::<_, bool>(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })
            .map_err(storage)?;
        let mut files = Vec::new();
        for row in rows {
            let (path, status, reason, pack, sha256, size, stale, language, real_path) =
                row.map_err(storage)?;
            files.push(FileRecord {
                path,
                status: FileStatus::parse(&status)?,
                reason,
                pack,
                sha256,
                size,
                stale,
                language,
                real_path,
            });
        }
        Ok(files)
    }

    /// The occurrences of one file, sorted by span.
    pub fn occurrences(&self, path: &str) -> Result<Vec<OccurrenceRecord>, ScippyError> {
        let sql = format!(
            "SELECT o.start, o.end, o.role, {}
             FROM occurrence o
             JOIN file f ON f.id = o.file_id
             JOIN symbol s ON s.id = o.symbol_id
             LEFT JOIN file sf ON sf.id = s.file_id
             WHERE f.path = ?1
             ORDER BY o.start, o.end, s.symbol, o.role",
            symbol_columns("s", "sf")
        );
        let mut statement = self.tx.prepare(&sql).map_err(storage)?;
        let rows = statement
            .query_map([path], |r| {
                Ok((
                    span(r.get(0)?, r.get(1)?),
                    r.get::<_, String>(2)?,
                    symbol_at(r, 3)?,
                ))
            })
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            let (span, role, symbol) = row.map_err(storage)?;
            out.push(OccurrenceRecord {
                span,
                symbol,
                role: OccurrenceRole::parse(&role)?,
            });
        }
        Ok(out)
    }

    /// The definition sites of every indexed file, in a fixed order: path, extent start, extent
    /// end (longest first), anchor, kind, symbol. A `container` is an index into the result.
    pub fn sites(&self) -> Result<Vec<SiteRecord>, ScippyError> {
        let sql = format!(
            "SELECT s.id, f.path, s.kind, s.name, s.anchor_start, s.anchor_end, s.start, s.end,
                    s.body_start, s.body_end, s.container_id, y.kind, {}
             FROM site s
             JOIN file f ON f.id = s.file_id
             JOIN symbol y ON y.id = s.symbol_id
             LEFT JOIN file sf ON sf.id = y.file_id
             ORDER BY f.path, s.start, s.end DESC, s.anchor_start, s.anchor_end, s.kind,
                      y.symbol, s.id",
            symbol_columns("y", "sf")
        );
        let mut statement = self.tx.prepare(&sql).map_err(storage)?;
        let rows = statement
            .query_map([], |r| {
                let body_start: Option<u32> = r.get(8)?;
                let body_end: Option<u32> = r.get(9)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    SiteRecord {
                        path: r.get(1)?,
                        kind: r.get(2)?,
                        name: r.get(3)?,
                        anchor: span(r.get(4)?, r.get(5)?),
                        extent: span(r.get(6)?, r.get(7)?),
                        body: body_start.zip(body_end),
                        container: None,
                        symbol_kind: r.get(11)?,
                        symbol: symbol_at(r, 12)?,
                    },
                    r.get::<_, Option<i64>>(10)?,
                ))
            })
            .map_err(storage)?;
        let mut sites = Vec::new();
        let mut containers = Vec::new();
        let mut index: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        for row in rows {
            let (id, site, container) = row.map_err(storage)?;
            index.insert(id, sites.len());
            sites.push(site);
            containers.push(container);
        }
        for (site, container) in sites.iter_mut().zip(containers) {
            site.container = match container {
                None => None,
                Some(id) => Some(*index.get(&id).ok_or_else(|| missing("a container site"))?),
            };
        }
        Ok(sites)
    }

    /// The references that match the query, sorted by path and span.
    pub fn references(&self, q: ReferenceQuery) -> Result<Vec<ReferenceRecord>, ScippyError> {
        let sql = format!(
            "SELECT f.path, r.start, r.end, r.kind, r.outcome, r.reason, r.limited, r.ambiguity, r.unordered, r.id, {}
             FROM reference r
             JOIN file f ON f.id = r.file_id
             LEFT JOIN symbol t ON t.id = r.target_id
             LEFT JOIN file tf ON tf.id = t.file_id
             WHERE (?1 IS NULL OR f.path = ?1) AND (?2 IS NULL OR r.outcome = ?2)
             ORDER BY f.path, r.start, r.end",
            symbol_columns("t", "tf")
        );
        let mut statement = self.tx.prepare(&sql).map_err(storage)?;
        type Raw = (
            String,
            (u32, u32),
            Option<String>,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
            i64,
            Option<SymbolRef>,
        );
        let rows = statement
            .query_map(params![q.path, q.outcome.map(OutcomeKind::as_str)], |r| {
                Ok::<Raw, _>((
                    r.get(0)?,
                    span(r.get(1)?, r.get(2)?),
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    optional_symbol_at(r, 10)?,
                ))
            })
            .map_err(storage)?;
        let mut candidates = self
            .tx
            .prepare(&format!(
                "SELECT {} FROM reference_candidate c
                 JOIN symbol s ON s.id = c.symbol_id
                 LEFT JOIN file sf ON sf.id = s.file_id
                 WHERE c.reference_id = ?1 ORDER BY c.ordinal",
                symbol_columns("s", "sf")
            ))
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            let (path, span, kind, outcome, reason, limited, ambiguity, unordered, id, target) =
                row.map_err(storage)?;
            let outcome = match OutcomeKind::parse(&outcome)? {
                OutcomeKind::Resolved => StoredOutcome::Resolved {
                    target: target.ok_or_else(|| missing("a resolved target"))?,
                    limit: limited.as_deref().map(parse_kept_bound).transpose()?,
                },
                OutcomeKind::Ambiguous => StoredOutcome::Ambiguous {
                    candidates: Candidates::new(
                        candidates
                            .query_map([id], |r| symbol_at(r, 0))
                            .map_err(storage)?
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(storage)?,
                    )
                    .map_err(|found| {
                        ScippyError::Storage(format!(
                            "an ambiguous reference has {} candidates in the database: it needs at least two",
                            found.len()
                        ))
                    })?,
                    kind: ambiguity
                        .as_deref()
                        .map(parse_ambiguity)
                        .transpose()?
                        .ok_or_else(|| missing("an ambiguity kind"))?,
                    unordered,
                },
                OutcomeKind::Unresolved => StoredOutcome::Unresolved {
                    reason: reason.ok_or_else(|| missing("a reason"))?,
                },
                OutcomeKind::Bounded => StoredOutcome::Bounded {
                    bound: reason
                        .as_deref()
                        .map(parse_bound)
                        .transpose()?
                        .ok_or_else(|| missing("a bound"))?,
                },
            };
            out.push(ReferenceRecord {
                path,
                span,
                kind: kind.as_deref().map(parse_reference_kind).transpose()?,
                outcome,
            });
        }
        Ok(out)
    }

    /// The edges of one kind, or of every kind, sorted by file and span.
    pub fn edges(&self, kind: Option<EdgeKind>) -> Result<Vec<EdgeRecord>, ScippyError> {
        self.edges_where(&crate::query::EdgeQuery {
            kinds: kind.into_iter().collect(),
            ..Default::default()
        })
    }

    /// The diagnostics of the run, in the order that the run raised them.
    pub fn diagnostics(&self) -> Result<Vec<DiagnosticRecord>, ScippyError> {
        let mut statement = self
            .tx
            .prepare(
                "SELECT severity, stage, code, message, path, start, end FROM diagnostic ORDER BY id",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map([], |r| {
                let start: Option<u32> = r.get(5)?;
                let end: Option<u32> = r.get(6)?;
                Ok(DiagnosticRecord {
                    severity: r.get(0)?,
                    stage: r.get(1)?,
                    code: r.get(2)?,
                    message: r.get(3)?,
                    path: r.get(4)?,
                    span: start.zip(end),
                })
            })
            .map_err(storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage)
    }

    /// The source locations in `path` that support the relation to `target`.
    pub fn supports(
        &self,
        path: &str,
        target: &SymbolRef,
    ) -> Result<Vec<SupportRecord>, ScippyError> {
        let Some(target) = self.symbol_id(target)? else {
            return Ok(Vec::new());
        };
        let mut statement = self
            .tx
            .prepare(
                "SELECT s.start, s.end, s.kind, s.limited FROM support s
                 JOIN file f ON f.id = s.file_id
                 WHERE f.path = ?1 AND s.target_id = ?2 ORDER BY s.start, s.end",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![path, target], |r| {
                Ok((
                    span(r.get(0)?, r.get(1)?),
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            let (span, kind, limited) = row.map_err(storage)?;
            out.push(SupportRecord {
                path: path.to_owned(),
                span,
                kind: RelationKind::parse(&kind)?,
                limited: limited.as_deref().map(parse_kept_bound).transpose()?,
            });
        }
        Ok(out)
    }

    /// Read the text of a file again, and check its SHA-256 against the manifest.
    ///
    /// A file below the project root is read from `project_root`. A file that the run read
    /// from outside the root is read from the path that the run recorded.
    pub fn source(&self, project_root: &Path, path: &str) -> Result<Source, ScippyError> {
        let row: Option<(Option<String>, Option<String>)> = self
            .tx
            .query_row(
                "SELECT real_path, sha256 FROM file WHERE path = ?1",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        let Some((real_path, sha256)) = row else {
            return Err(ScippyError::Storage(format!(
                "no file {path:?} in the manifest"
            )));
        };
        let Some(sha256) = sha256 else {
            return Err(ScippyError::Storage(format!(
                "the manifest holds no hash for {path:?}"
            )));
        };
        let full: PathBuf = match real_path {
            Some(real) => PathBuf::from(real),
            None => {
                let relative = Path::new(path);
                if relative
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
                {
                    return Err(ScippyError::Storage(format!("bad file path {path:?}")));
                }
                project_root.join(relative)
            }
        };
        match fs::read(&full) {
            Ok(bytes) if sha256_hex(&bytes) == sha256 => match String::from_utf8(bytes) {
                Ok(text) => Ok(Source::Verified(text)),
                Err(_) => Ok(Source::Changed),
            },
            Ok(_) => Ok(Source::Changed),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Source::Missing),
            Err(source) => Err(ScippyError::Io { path: full, source }),
        }
    }

    /// The id of a symbol in this revision. Ids stay inside the crate.
    pub(crate) fn symbol_id(&self, symbol: &SymbolRef) -> Result<Option<i64>, ScippyError> {
        match &symbol.file {
            None => self
                .tx
                .query_row(
                    "SELECT id FROM symbol WHERE symbol = ?1 AND local = 0",
                    [&symbol.symbol],
                    |r| r.get(0),
                )
                .optional(),
            Some(file) => self
                .tx
                .query_row(
                    "SELECT s.id FROM symbol s JOIN file f ON f.id = s.file_id
                     WHERE s.symbol = ?1 AND s.local = 1 AND f.path = ?2",
                    params![symbol.symbol, file],
                    |r| r.get(0),
                )
                .optional(),
        }
        .map_err(storage)
    }
}

fn missing(what: &str) -> ScippyError {
    ScippyError::Storage(format!("the database lacks {what}"))
}
