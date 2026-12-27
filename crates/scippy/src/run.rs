//! One `scippy index` run: index, check the strictness, publish, and write the SCIP file.
//!
//! The order is fixed. The SCIP file comes last, so a failed run keeps the old one.

use scippy_core::{Diagnostic, IndexRequest, LanguagePack, StageLog, write_scip};
use scippy_store::StoreError;

use crate::{Databases, Error, Indexed, Published, ScopeResult, Strictness};

/// A finished run.
pub struct IndexRun {
    pub indexed: Indexed,
    /// `None` when the run had no database.
    pub published: Option<Published>,
    /// The check of the selection, for a run with [`Strictness::Scope`]. The run passed it.
    pub strict_scope: Option<ScopeResult>,
}

/// A failed run.
#[derive(Debug)]
pub struct IndexFailure {
    pub error: Error,
    /// The diagnostics of the run, when it failed for lost input. Else empty.
    pub diagnostics: Vec<Diagnostic>,
    /// The lost input inside the selection, when the run failed under [`Strictness::Scope`].
    pub strict_scope: Option<Box<ScopeResult>>,
}

impl<E: Into<Error>> From<E> for IndexFailure {
    fn from(error: E) -> Self {
        Self {
            error: error.into(),
            diagnostics: Vec::new(),
            strict_scope: None,
        }
    }
}

/// Index the project, publish to the databases, and write `request.output`.
///
/// A run that its strictness refuses opens no database and writes no file.
pub fn index_and_publish(
    request: &IndexRequest,
    packs: &[&dyn LanguagePack],
    strictness: &Strictness,
    databases: Option<&Databases>,
) -> Result<IndexRun, IndexFailure> {
    let mut stages = StageLog::new();
    let mark = stages.start();
    // The analysis needs every file that the run writes: links to them must not depend on
    // whether an earlier run left them there.
    let mut analyzed = request.clone();
    analyzed.databases = databases
        .iter()
        .flat_map(|d| [&d.facts].into_iter().chain(&d.identity))
        .cloned()
        .collect();
    let indexed = Indexed::new(&analyzed, packs)?;
    stages.add("analyze", mark);
    let strict_scope = strictness
        .check(indexed.snapshot())
        .map_err(|refusal| IndexFailure {
            error: StoreError::Incomplete.into(),
            diagnostics: indexed.report().diagnostics.clone(),
            strict_scope: refusal.scope.map(Box::new),
        })?;
    // The trace file is output. It comes after the check, so a refusal never writes it.
    indexed.result().write_trace()?;
    let mark = stages.start();
    let scip = indexed.scip_bytes()?;
    stages.add("encode_scip", mark);
    let mark = stages.start();
    let published = databases
        .map(|databases| {
            indexed.publish(&Databases {
                strict: strictness.recorded(),
                ..databases.clone()
            })
        })
        .transpose()?;
    stages.add("publish", mark);
    let mark = stages.start();
    write_scip(&request.output, scip).map_err(|error| match &published {
        Some(published) => Error::ScipAfterPublish {
            revision: published.revision,
            error,
        },
        None => error.into(),
    })?;
    stages.add("write_scip", mark);
    stages.print("index");
    Ok(IndexRun {
        indexed,
        published,
        strict_scope,
    })
}
