//! `scippy metalayer check`: is the index fresh.
//!
//! Fresh means that the index holds what a run would read now. The command compares each manifest
//! file that has a stored hash with the disk. It does the same for the support files, such as
//! `pyproject.toml`, and it looks again for the paths that links name and no pack indexes. The
//! support files include the settings, the ignore files and the manifests. It walks the project as
//! a run does, to find new files, ignore files and manifests: a new note in any folder can be the
//! target of a link by name, and a new manifest can change what an import names. It can also
//! compare the SCIP file (`--scip`). It exits 3 when the index is stale. It ignores `--limit`: a
//! list of this value is never cut.
//!
//! A project that cannot be walked, such as one with invalid settings, fails the command. When
//! the index is known to be stale all the same, the command says so, and warns that it did not
//! look for new files.
//!
//! With `--strict-scope`, it also checks that the revision lost no input inside a selection of
//! path prefixes. It exits 3 when it did.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy::model::Snapshot;
use scippy::store::{FileState, compare_file, file_state, input_state, probe_state};
use scippy::{Scippy, Scope};
use scippy_core::{IndexRequest, InputLimits, ScippyError, discover_files};
use serde_json::json;

use super::common::{CliError, Common, Output, execute};

/// Check whether the index is fresh.
///
/// Exit code 0: fresh. Exit code 3: stale. The command ignores `--limit`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(flatten)]
    common: Common,
    /// The project root to compare with. The default is the project root that the database
    /// stores.
    #[arg(long, alias = "root", value_name = "PROJECT_ROOT")]
    project_root: Option<PathBuf>,
    /// Compare this SCIP file with the size and the SHA-256 of the revision.
    #[arg(long, value_name = "PATH")]
    scip: Option<PathBuf>,
    /// Also check that the revision lost no input inside this path prefix. Repeat the flag for
    /// more prefixes. The rules are the rules of `scippy index --strict-scope`: a loss inside
    /// the selection, or a loss of the whole run, fails the check with exit code 3. The output
    /// lists the lost files, the diagnostics, and the losses.
    #[arg(long = "strict-scope", value_name = "PATH_PREFIX")]
    strict_scope: Vec<String>,
}

/// The files that a run would read now and the revision lacks, also new ignore files and
/// manifests, sorted.
///
/// No limit applies to the walk. The revision has a row for each file that a limit made its run
/// skip, so a file without a row is new, however large it is.
fn new_files(root: &Path, output: &Path, snapshot: &Snapshot) -> Result<Vec<String>, ScippyError> {
    // The walk skips `output`, as a run skips the SCIP file that it writes.
    let mut request = IndexRequest::new(root, output);
    request.limits = InputLimits {
        max_file_bytes: u64::MAX,
        max_total_bytes: u64::MAX,
    };
    let found = discover_files(&request, &Scippy::packs())?;
    let files: BTreeSet<&str> = snapshot.files.iter().map(|f| f.path.as_str()).collect();
    // A recorded ignore file or manifest is compared as a support file.
    let inputs: BTreeSet<&str> = snapshot
        .run
        .inputs
        .iter()
        .map(|i| i.path.as_str())
        .collect();
    let new_files = found.files.iter().map(|(path, _)| path.as_str());
    let new_files = new_files.filter(|path| !files.contains(path));
    let support = found.ignore_files.iter().chain(&found.manifests);
    let new_support = support.map(String::as_str);
    let new_support = new_support.filter(|path| !inputs.contains(path));
    // A manifest can be a source file too.
    let new: BTreeSet<&str> = new_files.chain(new_support).collect();
    Ok(new.into_iter().map(str::to_owned).collect())
}

fn scip_state(state: FileState) -> &'static str {
    match state {
        FileState::Ok => "ok",
        FileState::Missing => "missing",
        _ => "changed",
    }
}

pub fn run(args: Args) -> ExitCode {
    execute("check", &args.common, |facts| {
        let snapshot = &facts.snapshot;
        let scope_result = match args.strict_scope.is_empty() {
            true => None,
            false => Some(
                Scope::new(&args.strict_scope)
                    .map_err(CliError::bad_argument)?
                    .check(snapshot),
            ),
        };
        let root = match &args.project_root {
            Some(root) => root.clone(),
            None => PathBuf::from(&snapshot.run.project_root),
        };
        let files = &snapshot.files;
        let (mut ok, mut unchecked) = (0_usize, 0_usize);
        let (mut changed, mut missing, mut stale) = (Vec::new(), Vec::new(), Vec::new());
        for file in files {
            let path = file.path.to_string();
            // The record carries the stale flag of the run. A stale file is also checked now.
            if file.stale {
                stale.push(path.clone());
            }
            match file_state(&root, file)? {
                FileState::Ok => ok += 1,
                FileState::Changed => changed.push(path),
                FileState::Missing => missing.push(path),
                FileState::Unchecked => unchecked += 1,
            }
        }

        // The support files shape the facts, so a change in one makes the index stale. The
        // paths go to the same lists as the files: a client reads one set of lists.
        for input in &snapshot.run.inputs {
            match input_state(&root, input)? {
                FileState::Changed => changed.push(input.path.clone()),
                FileState::Missing => missing.push(input.path.clone()),
                _ => {}
            }
        }
        // A link can name a path that no pack indexes. Its appearance or removal changes the
        // facts.
        for probe in &snapshot.run.probes {
            match probe_state(&root, probe) {
                FileState::Changed => changed.push(probe.path.clone()),
                FileState::Missing => missing.push(probe.path.clone()),
                _ => {}
            }
        }
        changed.sort();
        changed.dedup();
        missing.sort();
        missing.dedup();

        let scip = match &args.scip {
            None => "not_checked",
            Some(path) => {
                let revision = &facts.revision;
                scip_state(compare_file(
                    path,
                    Some(revision.scip_size),
                    &revision.scip_sha256,
                )?)
            }
        };
        let scope_ok = scope_result.as_ref().is_none_or(|r| r.complete());
        let differs = !(changed.is_empty() && missing.is_empty() && stale.is_empty())
            || scip == "changed"
            || scip == "missing";

        let output_file = args.scip.as_deref().unwrap_or(&args.common.db);
        let (new, walk_error) = match new_files(&root, output_file, snapshot) {
            Ok(new) => (new, None),
            // A run would fail now. When the command has something to report all the same, as
            // after an edit that broke the settings, it does, with the error as a warning.
            Err(e) if differs || !scope_ok => (Vec::new(), Some(e.to_string())),
            Err(e @ ScippyError::InvalidRoot { .. }) => {
                return Err(CliError::bad_argument(e.to_string()));
            }
            Err(e) => return Err(e.into()),
        };
        if let Some(error) = &walk_error {
            eprintln!("scippy: warning: cannot look for new files: {error}");
        }
        let fresh = !differs && new.is_empty() && walk_error.is_none();
        let mut text = String::new();
        let _ = writeln!(text, "{}", if fresh { "fresh" } else { "stale" });
        let _ = writeln!(
            text,
            "ok {ok}  changed {}  missing {}  stale {}  new {}  unchecked {unchecked}",
            changed.len(),
            missing.len(),
            stale.len(),
            new.len(),
        );
        let _ = writeln!(text, "scip  {scip}");
        for (state, paths) in [
            ("changed", &changed),
            ("missing", &missing),
            ("stale", &stale),
            ("new", &new),
        ] {
            for path in paths {
                let _ = writeln!(text, "{state}  {path}");
            }
        }

        if let Some(result) = &scope_result {
            let state = if result.complete() {
                "complete"
            } else {
                "incomplete"
            };
            let _ = writeln!(text, "strict scope {}  {state}", result.prefixes.join(", "));
            for line in result.lines() {
                let _ = writeln!(text, "lost  {line}");
            }
        }

        let value = json!({
            "fresh": fresh,
            "counts": {
                "ok": ok,
                "changed": changed.len(),
                "missing": missing.len(),
                "stale": stale.len(),
                "new": new.len(),
                "unchecked": unchecked,
            },
            "changed": changed,
            "missing": missing,
            "stale": stale,
            "new": new,
            "scip": {"state": scip},
        });
        let mut value = value;
        // The key exists only for a run with `--strict-scope`, so the contract of a plain check
        // does not change.
        if let (Some(result), Some(object)) = (&scope_result, value.as_object_mut()) {
            object.insert("strict_scope".into(), result.to_json());
        }
        // Only here is an empty `new` no answer.
        if let (Some(error), Some(object)) = (walk_error, value.as_object_mut()) {
            object.insert("walk_error".into(), error.into());
        }
        let mut output = Output::new(value, text);
        if !fresh || !scope_ok {
            output.exit = 3;
        }
        Ok(output)
    })
}
