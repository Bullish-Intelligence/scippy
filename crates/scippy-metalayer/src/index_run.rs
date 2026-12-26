//! The publish-then-write flow of one `scippy index` run.
//!
//! The order is fixed. The run indexes the project, checks the strictness, publishes to the
//! database, and writes the SCIP file last. A failed run keeps the old SCIP file.

use std::path::{Path, PathBuf};

use scippy_core::{
    AnalysisFile, AnalysisResult, Diagnostic, IndexReport, IndexRequest, LanguagePack, LossReason,
    PreparedWorkspace, RootMode, ScippyError, analyze, write_scip,
};

use crate::identity::{IdentityOptions, IdentityStore};
use crate::publish::root_key;
use crate::schema::RebuildGuard;
use crate::scope::ScopeResult;
use crate::strictness::Strictness;
use crate::{Metalayer, PublishOptions, RebindReport};

/// The id of the pack of notes.
const NOTES: &str = "notes";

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

/// What the result of a run adds to its report.
pub struct SnapshotFacts {
    /// The result flag `input_complete`: the run lost no input.
    pub input_complete: bool,
    /// The run lost input other than notes that are symbolic links or not UTF-8. Such a note is
    /// common in a project of code: a `CLAUDE.md` that links to `AGENTS.md`, or a text from
    /// another program. The run reports it, and `input_complete` is false, but it does not make
    /// the run incomplete for the exit code.
    pub lost_more_than_notes: bool,
    /// The result flag `analysis_exact`: no reference search stopped at a limit.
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
#[derive(Debug)]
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
    let workspace = PreparedWorkspace::new(request, packs)?;
    stages.add("prepare", mark);
    let mark = stages.start();
    let result = analyze(&workspace)?;
    stages.add("analyze", mark);
    // The check comes before any writer opens: a refusal writes no facts and no file.
    let mark = stages.start();
    if let Err(refusal) = strictness.check(&result) {
        return Err(IndexFailure {
            error: refusal.error(),
            diagnostics: result.report().diagnostics.clone(),
            strict_scope: refusal.scope,
        });
    }
    let strict_scope = strictness.selection(&result);
    stages.add("strict_check", mark);
    // The trace file is output. It comes after the check, so a refusal never writes it.
    result.write_trace()?;
    // Encode once. The result keeps the bytes: the publisher and the file writer share them.
    let mark = stages.start();
    let scip = result.scip_bytes()?;
    stages.add("encode_scip", mark);
    let mark = stages.start();
    let publication = match target {
        Some(target) => Some(publish(&result, strictness.recorded(), target)?),
        None => None,
    };
    stages.add("publish", mark);
    let mark = stages.start();
    let written = write_scip(&request.output, scip);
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
        input_complete: result.input_complete(),
        lost_more_than_notes: lost_more_than_notes(&result),
        analysis_exact: result.analysis_exact(),
        lost_files: result.lost_files().to_vec(),
        root_mode: result.root_mode(),
        strict_scope,
    };
    Ok(IndexRun {
        report: result.into_report(),
        facts,
        publication,
    })
}

/// See [`SnapshotFacts::lost_more_than_notes`].
fn lost_more_than_notes(result: &AnalysisResult) -> bool {
    result.lost_input().iter().any(|loss| {
        !matches!(
            loss.reason,
            LossReason::InvalidUtf8 | LossReason::SymlinkSkipped
        ) || !result.lost_files().iter().any(|file| {
            Some(file.path.as_str()) == loss.path()
                && file.pack.as_deref() == Some(NOTES)
                && file.reason == loss.reason.code()
        })
    })
}

fn publish(
    result: &scippy_core::AnalysisResult,
    strict: bool,
    target: &PublishTarget,
) -> Result<Publication, ScippyError> {
    let options = PublishOptions {
        record_strict: strict,
        replace_root_set: target.replace_root_set,
    };
    let mut stages = scippy_core::StageLog::new();
    let mark = stages.start();
    // A rebuild of an older database drops every fact, so every refusal of the run comes first:
    // the root set of the database, and then the identity store.
    let key = root_key(result);
    let project_root = result.project_root();
    let identity_options = IdentityOptions {
        root_key: Some(key.clone()),
        replace_root_set: target.replace_root_set,
    };
    let refuse_first = || -> Result<(), ScippyError> {
        if let Some(store) = &target.identity {
            IdentityStore::open(store, &identity_options)?;
        }
        Ok(())
    };
    let guard = RebuildGuard {
        root_key: &key,
        project_root: &project_root,
        replace_root_set: target.replace_root_set,
        refuse_first: &refuse_first,
    };
    let mut layer = Metalayer::open_guarded(&target.database, &guard)?;
    stages.add("open", mark);
    stages.print("publish");
    let published = match &target.identity {
        Some(store) => layer.publish_with_identity(result, &options, Path::new(store))?,
        None => layer.publish(result, &options)?,
    };
    Ok(Publication {
        database: target.database.clone(),
        revision: published.revision,
        skipped: published.skipped,
        rebind: published.rebind,
    })
}
