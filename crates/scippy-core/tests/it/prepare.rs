//! Pack preparation, the input limits, the manifests, and the explicit record of lost input.
//!
//! The core prepares every pack before discovery, also a pack that finds no file. A malformed
//! required configuration fails the run, whatever files the project holds. An error diagnostic
//! that no producer explained still makes the input incomplete, through a loss with no path.

use scippy_core::{
    Diagnostic, IndexRequest, InputLimits, InputLoss, InputProblem, LimitOverrides, LossReason,
    LossScope, PreparedWorkspace, ScippyError, Severity, Stage, discover_files,
};
use scippy_model::{FileStatus, sha256_hex};

use crate::pack::{LinePack, Settings, project};

fn error(code: &'static str, file: Option<&str>) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        stage: Stage::Discover,
        file: file.map(str::to_owned),
        range: None,
        code,
        message: "the probe reports an error".to_string(),
    }
}

#[test]
fn a_failed_preparation_gives_one_error_for_every_set_of_files() {
    let pack = LinePack::new(Settings {
        fail: true,
        ..Settings::default()
    });
    // No file, a file that no pack accepts, and a file that the pack accepts.
    let projects = [
        project(&[]),
        project(&[("private.py", "x = 1\n")]),
        project(&[("private.py", "x = 1\n"), ("n.txt", "decl x\n")]),
    ];
    for (_dir, request) in &projects {
        let Err(ScippyError::Prepare(error)) = PreparedWorkspace::new(request, &[&pack]) else {
            panic!("expected a preparation error");
        };
        assert!(error.to_string().contains("the settings are malformed"));
    }
    assert_eq!(pack.times_prepared(), 3);
}

#[test]
fn a_run_prepares_each_pack_once() {
    let pack = LinePack::default();
    let (_dir, request) = project(&[("a.txt", ""), ("b.txt", "")]);
    pack.analyze(&request);
    assert_eq!(pack.times_prepared(), 1);
}

#[test]
fn the_files_of_a_run_are_the_discovered_files() {
    let (_dir, request) = project(&[("b.txt", ""), ("a.txt", ""), ("c.py", "")]);
    let found = discover_files(&request, &[&LinePack::default()]).unwrap();
    let files: Vec<&str> = found.files.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(files, ["a.txt", "b.txt"]);
}

// ---- the manifests ----

/// The recorded manifest inputs and the losses of a project with this manifest.
fn with_manifest(manifest: Option<&[u8]>) -> (Vec<(String, Option<String>)>, usize, usize) {
    let (dir, request) = project(&[("a.txt", "")]);
    if let Some(bytes) = manifest {
        std::fs::write(dir.path().join("lines.toml"), bytes).unwrap();
    }
    let pack = LinePack::default();
    let result = pack.analyze(&request);
    let snapshot = result.snapshot();
    let inputs = snapshot.run.inputs.iter();
    let inputs = inputs.filter(|i| i.path != "scippy.toml");
    let seen = pack.seen.lock().unwrap();
    (
        inputs.map(|i| (i.path.clone(), i.sha256.clone())).collect(),
        snapshot.losses.len(),
        seen.iter().filter(|(path, _)| path == "lines.toml").count(),
    )
}

#[test]
fn a_run_records_the_hash_of_each_manifest_and_a_missing_root_manifest() {
    let row = |sha256| vec![("lines.toml".to_owned(), sha256)];
    assert_eq!(with_manifest(None), (row(None), 0, 0));
    let hash = Some(sha256_hex(b"a = 1\n"));
    assert_eq!(with_manifest(Some(b"a = 1\n")), (row(hash), 0, 1));
    // A manifest that is not UTF-8 is lost, and the pack does not see it.
    let hash = Some(sha256_hex(b"\xff"));
    assert_eq!(with_manifest(Some(b"\xff")), (row(hash), 1, 0));
}

// ---- lost input ----

fn result_with(settings: Settings) -> scippy_core::AnalysisResult {
    let (_dir, request) = project(&[("n.txt", "decl x\n")]);
    LinePack::new(settings).analyze(&request)
}

#[test]
fn an_error_with_no_producer_record_still_makes_the_input_incomplete() {
    let result = result_with(Settings {
        diagnostic: Some(error("probe-failure", None)),
        ..Settings::default()
    });
    assert!(!result.snapshot().input_complete());
    assert_eq!(
        result.snapshot().losses,
        [InputLoss::run(LossReason::UnclassifiedError)]
    );
}

#[test]
fn a_producer_record_explains_its_error() {
    // One constructor makes the record and the diagnostic: they name the same path and code.
    let result = result_with(Settings {
        problem: Some(InputProblem::at(
            Severity::Error,
            Stage::Discover,
            LossReason::ManifestError,
            "n.txt",
            "the probe reports an error".to_string(),
        )),
        ..Settings::default()
    });
    let snapshot = result.snapshot();
    let [loss] = &snapshot.losses[..] else {
        panic!("one loss: {:?}", snapshot.losses);
    };
    assert_eq!(loss.reason, LossReason::ManifestError);
    assert!(matches!(loss.scope, LossScope::Path(_)));
    assert_eq!(
        snapshot.diagnostics[0].code,
        LossReason::ManifestError.code()
    );
}

#[test]
fn a_run_without_a_loss_is_complete() {
    let result = result_with(Settings::default());
    assert!(result.snapshot().input_complete());
    assert!(result.snapshot().losses.is_empty());
}

// ---- the input limits ----

/// The indexed and the lost files of a small file and a file of 21 bytes.
fn files(pack: &LinePack, change: impl Fn(&mut IndexRequest)) -> (usize, usize) {
    let (_dir, mut request) = project(&[
        ("small.txt", "decl x\n"),
        ("big.txt", "decl a_very_long_key\n"),
    ]);
    change(&mut request);
    let result = pack.analyze(&request);
    let all = &result.snapshot().files;
    let indexed = all
        .iter()
        .filter(|f| f.status == FileStatus::Indexed)
        .count();
    (indexed, all.len() - indexed)
}

fn limited(max_file_bytes: u64) -> LinePack {
    LinePack::new(Settings {
        limits: Some(InputLimits {
            max_file_bytes,
            max_total_bytes: 1000,
        }),
        ..Settings::default()
    })
}

#[test]
fn the_limits_come_from_the_pack_unless_the_caller_fixes_them() {
    // The pack allows 8 bytes: the big file is lost, the small file is indexed.
    let pack = limited(8);
    let defaults = |r: &mut IndexRequest| r.limit_overrides = Some(LimitOverrides::default());
    assert_eq!(files(&pack, defaults), (1, 1));
    let fixed = |file: u64, total: Option<u64>| {
        move |r: &mut IndexRequest| {
            r.limit_overrides = Some(LimitOverrides {
                max_file_bytes: Some(file),
                max_total_bytes: total,
            });
        }
    };
    assert_eq!(files(&pack, fixed(100, None)), (2, 0));
    // 22 bytes hold the big file and no more.
    assert_eq!(files(&pack, fixed(100, Some(22))), (1, 1));
    // A pack with no limits leaves the default.
    assert_eq!(files(&LinePack::default(), defaults), (2, 0));
}

#[test]
fn without_overrides_the_run_uses_the_limits_of_the_request() {
    let of_request = |r: &mut IndexRequest| r.limits.max_file_bytes = 8;
    assert_eq!(files(&limited(1000), of_request), (1, 1));
}
