//! The Loci pack runs beside the stack-graphs packs when `--jobs` is 2 or more. The index, the
//! trace, and the report equal those of a run with `--jobs 1`, which runs the packs one by one.

use crate::common;

use std::fs;
use std::path::Path;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A vault of notes and code. Notes link to code, to notes, and to missing files. The Python
/// files import each other. A stub document, a lost file, and an unresolved link give the merge
/// of the reports something to add.
fn write_vault(root: &Path) {
    write(root, ".loci/vault.toml", "schema = 1\nid = \"mixed\"\n");
    write(
        root,
        "Home.md",
        "# Home\n\n[[Local]]\n[[lib.py]]\n[util](pkg/util.py)\n[[missing.py]]\n[[Local#Nope]]\n",
    );
    write(
        root,
        "Local.md",
        "# Local\n\nBack to [[Home]] and [[pkg/util.py]].\n",
    );
    write(root, "Broken.md", "---\nbad: [unclosed\n---\n\n# Broken\n");
    write(
        root,
        "lib.py",
        "from pkg.util import helper\n\n\nclass Base:\n    def go(self):\n        return helper()\n\n\n\
         class Child(Base):\n    def go(self):\n        return super().go()\n",
    );
    write(root, "pkg/__init__.py", "");
    write(
        root,
        "pkg/util.py",
        "def helper():\n    return undefined_name\n\n\ndef again():\n    return helper()\n",
    );
    write(root, "broken.py", "def (:\n");
    write(
        root,
        "pyproject.toml",
        "[project]\nname = \"mixed\"\nversion = \"1\"\n",
    );
}

struct Result {
    scip: Vec<u8>,
    trace: Vec<u8>,
    stdout: String,
    stderr: String,
    exit: Option<i32>,
}

fn run(root: &Path, work: &Path, jobs: &str) -> Result {
    let output = work.join(format!("jobs-{jobs}.scip"));
    let trace = work.join(format!("jobs-{jobs}.trace"));
    let out = common::scippy()
        .args(["index", root.to_str().unwrap(), "--output"])
        .arg(&output)
        .arg("--trace")
        .arg(&trace)
        .args(["--jobs", jobs])
        .output()
        .unwrap();
    assert!(
        common::finished(&out),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The text names the output file. Replace it, so the runs can compare equal.
    let name =
        |text: &[u8]| String::from_utf8_lossy(text).replace(output.to_str().unwrap(), "OUTPUT");
    Result {
        scip: fs::read(&output).unwrap(),
        trace: fs::read(&trace).unwrap(),
        stdout: name(&out.stdout),
        stderr: name(&out.stderr),
        exit: out.status.code(),
    }
}

#[test]
fn the_packs_beside_each_other_give_the_output_of_the_sequential_run() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("vault");
    write_vault(&root);
    let work = scratch.path();
    let one = run(&root, work, "1");
    assert!(!one.scip.is_empty());
    assert!(!one.trace.is_empty());
    // The fixture must hold input that the report counts: a lost file and a diagnostic.
    assert!(one.stdout.contains("files skipped") || one.stderr.contains("warning"));
    for jobs in ["2", "4"] {
        let many = run(&root, work, jobs);
        assert!(many.scip == one.scip, "the SCIP bytes with {jobs} jobs");
        assert!(many.trace == one.trace, "the trace with {jobs} jobs");
        assert_eq!(many.stdout, one.stdout, "the report with {jobs} jobs");
        assert_eq!(many.stderr, one.stderr, "the diagnostics with {jobs} jobs");
        assert_eq!(many.exit, one.exit, "the exit code with {jobs} jobs");
    }
}
