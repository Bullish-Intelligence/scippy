//! The output of `scippy index`: the text summary and the `--json` envelope.

use std::path::Path;
use std::process::ExitCode;

use scippy::model::FileStatus;
use scippy::{IndexRun, Indexed, ScopeResult};
use scippy_core::Diagnostic;
use serde_json::{Value, json};

use crate::metalayer::{CliError, run_envelope};

/// The exit code of a run that finished with lost input or an inexact analysis, without a
/// failure. `--strict` turns lost input into a failure (code 1) before this.
pub const EXIT_INCOMPLETE: u8 = 3;

/// The exit code of a run that finished: 0 when the run lost no input and its analysis is
/// exact, else [`EXIT_INCOMPLETE`]. A lost note that is not UTF-8 or is a symbolic link keeps the
/// code 0: the run warns about it, and `input_complete` is false.
pub fn exit_code(indexed: &Indexed) -> ExitCode {
    if !indexed.lost_more_than_notes() && indexed.analysis_exact() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_INCOMPLETE)
    }
}

/// The text of the human mode. Each line ends with a new line.
pub fn text(run: &IndexRun) -> String {
    let mut text = format!("{}\n", run.indexed.report());
    if let Some(scope) = &run.strict_scope {
        text.push_str(&format!(
            "strict scope {}: no lost input inside the selection\n",
            scope.prefixes.join(", ")
        ));
    }
    if let Some(published) = &run.published {
        text.push_str(&format!("metalayer revision: {}", published.revision));
        if published.skipped {
            text.push_str(" (kept: nothing changed, publish skipped)");
        }
        text.push('\n');
        if let Some(r) = &published.bind {
            if r.skipped {
                text.push_str("identity: unchanged\n");
            } else {
                text.push_str(&format!(
                    "identity: bound {}, minted {}, ambiguous {}, orphaned {}, collected {}\n",
                    r.bound_total(),
                    r.minted,
                    r.ambiguous,
                    r.orphaned,
                    r.collected
                ));
            }
        }
    }
    text
}

/// The envelope of the `--json` mode. `output` is the SCIP file, and `database` is the facts
/// database of the run.
///
/// It has the head of the facts envelope and its flags `input_complete` and `analysis_exact`. It
/// has no `revision` block: the revision of a publish is in `value.metalayer`.
pub fn envelope(run: &IndexRun, output: &Path, database: Option<&Path>) -> Value {
    let r = run.indexed.report();
    let snapshot = run.indexed.snapshot();
    let lost: Vec<Value> = snapshot
        .files
        .iter()
        .filter(|f| f.status != FileStatus::Indexed)
        .map(|f| {
            json!({
                "path": f.path.as_str(),
                "status": f.status.code(),
                "reason": f.status.reason(),
                "pack": f.pack,
                "real_path": f.real_path,
                "sha256": f.sha256,
            })
        })
        .collect();
    let metalayer = run.published.as_ref().map(|p| {
        let identity = p.bind.as_ref().map(|i| {
            json!({
                "skipped": i.skipped,
                "bound": i.bound_total(),
                "minted": i.minted,
                "ambiguous": i.ambiguous,
                "orphaned": i.orphaned,
                "collected": i.collected,
            })
        });
        json!({
            "database": database.map(Path::to_string_lossy),
            "revision": p.revision,
            "publish_skipped": p.skipped,
            "identity": identity,
        })
    });
    let m = &r.multi_target;
    let b = &r.bounded_by_kind;
    let w = &r.search_work;
    let mut value = json!({
        "output": {
            "scip": output.to_string_lossy(),
        },
        "files": {
            "discovered": r.files_discovered,
            "indexed": r.files_indexed,
            "skipped": r.files_skipped,
            "shadowed": r.files_shadowed,
            "discovery_skipped": r.discovery_skipped,
        },
        "declarations": r.declarations,
        "occurrences": r.occurrences,
        "references": {
            "resolved": r.references_resolved,
            "external": r.references_external,
            "unresolved": r.references_unresolved,
            "ambiguous": r.references_ambiguous,
            "union": r.references_union,
            "bounded": r.references_bounded,
            "bounded_by_kind": {
                "work": b.work,
                "queue_length": b.queue_length,
                "arena_cells": b.arena_cells,
                "failed": b.failed,
            },
            "search_work": {
                "searches": w.searches,
                "work_total": w.work_total,
                "work_max": w.work_max,
                "queue_length_max": w.queue_length_max,
                "arena_cells_max": w.arena_cells_max,
            },
            "unresolved_reasons": r.unresolved_reasons,
            "unjoined_end_kinds": r.unjoined_end_kinds,
            "multi_target": {
                "raw": m.raw,
                "shadow_filtered": m.shadow_filtered,
                "pack_refused": m.pack_refused,
                "nearest_binding": m.nearest_binding,
                "alias_collapsed": m.alias_collapsed,
                "builtin_shadow": m.builtin_shadow,
                "same_symbol": m.same_symbol,
                "ambiguous": m.ambiguous,
                "unresolved": m.unresolved,
                "bounded": m.bounded,
            },
        },
        "graph_cache": {
            "enabled": r.graph_cache_enabled,
            "hits": r.graph_cache_hits,
            "misses": r.graph_cache_misses,
            "failures": r.graph_cache_failures,
        },
        "lost_files": lost,
        "project_root_only": snapshot.run.root_mode.is_project_only(),
        "roots_links_only": snapshot.run.root_mode.is_links_only(),
        "stale_files": r.stale_files,
        "diagnostics": r.diagnostics.iter().map(diagnostic).collect::<Vec<_>>(),
        "metalayer": metalayer,
    });
    // The key appears only when the run reuses roots, so other envelopes stay as they were.
    if r.root_reuse_enabled {
        value["root_reuse"] = json!({
            "reused": r.root_reuse_hits(),
            "indexed": r.root_reuse_misses(),
            "roots": r.root_reuse.iter().map(|root| json!({
                "root": root.shard,
                "reused": root.reused,
            })).collect::<Vec<_>>(),
        });
    }
    // The key exists only for a run with `--strict-scope`, so the contract of a plain run
    // does not change.
    if let (Some(scope), Some(object)) = (&run.strict_scope, value.as_object_mut()) {
        object.insert("strict_scope".into(), scope.to_json());
    }
    run_envelope(
        "index",
        snapshot.input_complete(),
        snapshot.analysis_exact(),
        value,
    )
}

fn diagnostic(d: &Diagnostic) -> Value {
    json!({
        "severity": format!("{:?}", d.severity).to_lowercase(),
        "stage": format!("{:?}", d.stage).to_lowercase(),
        "code": d.code,
        "file": d.file,
        "range": d.range,
        "message": d.message,
    })
}

/// The error envelope of a failed run. A run that `--strict-scope` refused adds the check of the
/// selection as `error.strict_scope`: it has the shape of `value.strict_scope` of a passed run,
/// with the lost files, the diagnostics, and the losses inside the selection.
pub fn error_envelope(error: scippy::Error, strict_scope: Option<&ScopeResult>) -> Value {
    let mut envelope = crate::metalayer::error_envelope("index", &CliError::from(error));
    if let (Some(scope), Some(error)) = (strict_scope, envelope.get_mut("error")) {
        error["strict_scope"] = scope.to_json();
    }
    envelope
}
