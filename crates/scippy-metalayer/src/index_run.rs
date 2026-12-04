//! The publish-then-write flow of one `scippy index` run.
//!
//! The order is fixed. The run indexes the project, applies `--strict`, publishes to the
//! database, and writes the SCIP file last. A failed run keeps the old SCIP file.

use std::path::{Path, PathBuf};

use scippy_core::{
    AnalysisFile, Diagnostic, IndexReport, IndexRequest, LanguagePack, RootMode, ScippyError,
    index_project_for_publish, write_scip,
};

use crate::scope::{Scope, ScopeResult, check_snapshot};
use crate::{Metalayer, PublishOptions, RebindReport};

/// When the run refuses lost input.
#[derive(Clone, Debug, Default)]
pub enum Strictness {
    /// The run never refuses for lost input.
    #[default]
    Off,
    /// The run refuses when it lost any input: the flag `input_complete` is false.
    Run,
    /// The run refuses only when it lost input inside the selection. Lost input outside it
    /// does not matter. The database then records `strict` as false, because the revision does
    /// not hold the selection.
    Scope(Scope),
}

impl Strictness {
    /// The strictness of the flags `--strict` and `--strict-scope`. A selection implies a
    /// strict run, and it narrows the check.
    pub fn from_flags(strict: bool, scope: &[String]) -> Result<Self, String> {
        if !scope.is_empty() {
            return Ok(Self::Scope(Scope::new(scope)?));
        }
        Ok(if strict { Self::Run } else { Self::Off })
    }
}

/// What the run does with a metalayer database.
#[derive(Clone, Debug)]
pub struct PublishTarget {
    /// The database file.
    pub database: PathBuf,
    /// The identity store. `None` publishes without it.
    pub identity: Option<PathBuf>,
    /// Replace the root set of the database when it holds another project root.
    pub replace_root_set: bool,
}

/// What the snapshot of a run adds to its report.
pub struct SnapshotFacts {
    /// The snapshot flag `input_complete`: the run lost no input.
    pub input_complete: bool,
    /// The snapshot flag `analysis_exact`: no reference search stopped at a limit.
    pub analysis_exact: bool,
    /// Every accepted file that the run did not index, with its status.
    pub lost_files: Vec<AnalysisFile>,
    /// Which roots the run read.
    pub root_mode: RootMode,
    /// The result of the check of the selection, for a run with `--strict-scope`. The run
    /// passed it, or the run would have failed.
    pub strict_scope: Option<ScopeResult>,
}

/// What a run published to the metalayer database.
pub struct Publication {
    pub database: PathBuf,
    /// The id of the revision that holds the facts of the run. It is the revision that the run
    /// committed, or the revision that it kept when `skipped` is true.
    pub revision: i64,
    /// The publish found that the stored revision already holds the facts of the run. It wrote
    /// no new revision.
    pub skipped: bool,
    /// `None` when the run used no identity store.
    pub rebind: Option<RebindReport>,
}

/// A finished run.
pub struct IndexRun {
    pub report: IndexReport,
    pub facts: SnapshotFacts,
    /// `None` when the run had no database.
    pub publication: Option<Publication>,
}

/// A failed run.
pub struct IndexFailure {
    pub error: ScippyError,
    /// The diagnostics of the run, when it failed under `--strict` for lost input. Else empty.
    pub diagnostics: Vec<Diagnostic>,
    /// The lost input inside the selection, when the run failed under `--strict-scope`.
    pub strict_scope: Option<Box<ScopeResult>>,
}

impl From<ScippyError> for IndexFailure {
    fn from(error: ScippyError) -> Self {
        Self {
            error,
            diagnostics: Vec::new(),
            strict_scope: None,
        }
    }
}

/// Index the project, publish to the database, and write `request.output`.
///
/// A strict run with lost input opens no database and writes no file. A run with a selection
/// refuses only for lost input inside the selection.
pub fn index_and_publish(
    request: &IndexRequest,
    packs: &[&dyn LanguagePack],
    strictness: &Strictness,
    target: Option<&PublishTarget>,
) -> Result<IndexRun, IndexFailure> {
    let mut stages = scippy_core::StageLog::new();
    let mark = stages.start();
    let (_, snapshot) = index_project_for_publish(request, packs)?;
    stages.add("index_project", mark);
    let mark = stages.start();
    let mut strict_scope = None;
    match strictness {
        Strictness::Off => {}
        Strictness::Run => {
            if !snapshot.input_complete() {
                return Err(IndexFailure {
                    error: ScippyError::Incomplete,
                    diagnostics: snapshot.report().diagnostics.clone(),
                    strict_scope: None,
                });
            }
        }
        Strictness::Scope(scope) => {
            let result = check_snapshot(scope, &snapshot);
            if !result.complete() {
                return Err(IndexFailure {
                    error: ScippyError::Incomplete,
                    diagnostics: snapshot.report().diagnostics.clone(),
                    strict_scope: Some(Box::new(result)),
                });
            }
            strict_scope = Some(result);
        }
    }
    stages.add("strict_check", mark);
    // Encode once. The publisher and the file writer share the bytes.
    let mark = stages.start();
    let scip = snapshot.encode_scip()?;
    stages.add("encode_scip", mark);
    let mark = stages.start();
    let publication = match target {
        Some(target) => Some(publish(
            &snapshot,
            &scip,
            matches!(strictness, Strictness::Run),
            target,
        )?),
        None => None,
    };
    stages.add("publish", mark);
    let mark = stages.start();
    let written = write_scip(&request.output, &scip);
    stages.add("write_scip", mark);
    stages.print("index");
    written.map_err(|e| match &publication {
        Some(p) => ScippyError::Storage(format!(
            "revision {} is committed, but the SCIP file failed: {e}",
            p.revision
        )),
        None => e,
    })?;
    let facts = SnapshotFacts {
        input_complete: snapshot.input_complete(),
        analysis_exact: snapshot.analysis_exact(),
        lost_files: snapshot.lost_files().to_vec(),
        root_mode: snapshot.root_mode(),
        strict_scope,
    };
    Ok(IndexRun {
        report: snapshot.into_report(),
        facts,
        publication,
    })
}

fn publish(
    snapshot: &scippy_core::AnalysisResult,
    scip: &[u8],
    strict: bool,
    target: &PublishTarget,
) -> Result<Publication, ScippyError> {
    let options = PublishOptions {
        strict,
        replace_root_set: target.replace_root_set,
    };
    let mut stages = scippy_core::StageLog::new();
    let mark = stages.start();
    let mut layer = Metalayer::open(&target.database)?;
    stages.add("open", mark);
    stages.print("publish");
    let published = match &target.identity {
        Some(store) => layer.publish_with_identity(snapshot, scip, &options, Path::new(store))?,
        None => layer.publish(snapshot, scip, &options)?,
    };
    Ok(Publication {
        database: target.database.clone(),
        revision: published.revision,
        skipped: published.skipped,
        rebind: published.rebind,
    })
}
