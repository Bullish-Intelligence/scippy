//! `reuse_unchanged_roots`: a run that takes the saved output of an unchanged root gives the same
//! SCIP bytes and the same facts as a clean run.
//!
//! The vault has three roots. The root `a` depends on the root `b` through its `pyproject.toml`.
//! The root `c` stands alone. One Python file lies in the vault root, outside every root.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{AnalysisSnapshot, IndexReport, IndexRequest, index_project_with_snapshot};
use scippy_loci::LociPack;
use scippy_python::PythonPack;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

struct Vault {
    _scratch: tempfile::TempDir,
    base: PathBuf,
    vault: PathBuf,
    cache: PathBuf,
}

const ROOTS: [&str; 3] = ["a", "b", "c"];

fn vault_toml(base: &Path, names: &[&str]) -> String {
    let mut text = String::from("schema = 1\nid = \"01a08b81-648f-70e8-bb5f-cd8c53f0f3a9\"\n\n");
    for name in names {
        text += &format!(
            "[[root]]\nname = \"{name}\"\npath = \"{}\"\nlister = \"walk\"\n\n",
            base.join("roots").join(name).display()
        );
    }
    text
}

fn vault() -> Vault {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let vault = base.join("vault");
    fs::create_dir_all(base.join("state")).unwrap();
    write(&vault, ".loci/vault.toml", &vault_toml(&base, &ROOTS));
    write(&vault, "Home.md", "# Home\n\n[[a/Guide]]\n");
    write(&vault, "tool.py", "def tool():\n    return 0\n");
    let roots = base.join("roots");
    write(&roots, "a/Guide.md", "# Guide\n");
    write(
        &roots,
        "a/pyproject.toml",
        "[project]\nname = \"pkga\"\ndependencies = [\"pkgb\"]\n",
    );
    write(&roots, "a/src/pkga/__init__.py", "");
    write(
        &roots,
        "a/src/pkga/main.py",
        "from pkgb.core import Base, helper\n\nclass Child(Base):\n    pass\n\nChild().stop()\nhelper()\n",
    );
    write(&roots, "b/pyproject.toml", "[project]\nname = \"pkgb\"\n");
    write(&roots, "b/src/pkgb/__init__.py", "");
    write(
        &roots,
        "b/src/pkgb/core.py",
        "class Base:\n    def stop(self):\n        return None\n\ndef helper():\n    return 1\n",
    );
    write(&roots, "c/pyproject.toml", "[project]\nname = \"pkgc\"\n");
    write(&roots, "c/src/pkgc/__init__.py", "");
    write(
        &roots,
        "c/src/pkgc/util.py",
        "def util():\n    return 3\n\nutil()\n",
    );
    Vault {
        cache: base.join("state/graphs.sqlite"),
        _scratch: scratch,
        base,
        vault,
    }
}

impl Vault {
    fn root(&self, name: &str) -> PathBuf {
        self.base.join("roots").join(name)
    }

    fn run(
        &self,
        name: &str,
        configure: impl FnOnce(&mut IndexRequest),
    ) -> (IndexReport, AnalysisSnapshot, Vec<u8>) {
        let output = self.base.join(format!("state/{name}.scip"));
        let mut request = IndexRequest::new(&self.vault, &output);
        request.jobs = 4;
        configure(&mut request);
        let (report, snapshot) =
            index_project_with_snapshot(&request, &[&PythonPack, &LociPack]).unwrap();
        let bytes = fs::read(&output).unwrap();
        (report, snapshot, bytes)
    }

    /// Index with reuse on and return the names of the shards that the run indexed, sorted.
    fn reuse(&self, step: &str, configure: impl Fn(&mut IndexRequest)) -> Reused {
        let (report, snapshot, bytes) = self.run(step, |r| {
            r.graph_cache = Some(self.cache.clone());
            r.reuse_unchanged_roots = true;
            configure(r);
        });
        assert!(report.root_reuse_enabled);
        let mut indexed: Vec<String> = report
            .root_reuse
            .iter()
            .filter(|r| !r.reused)
            .map(|r| r.shard.clone())
            .collect();
        indexed.sort();
        Reused {
            indexed,
            snapshot,
            bytes,
        }
    }

    /// Index with reuse on, then with no cache. The two must agree. Return the indexed shards.
    fn check(&self, step: &str, configure: impl Fn(&mut IndexRequest)) -> Vec<String> {
        let reused = self.reuse(step, &configure);
        let (_, clean, clean_bytes) = self.run(&format!("{step}-clean"), |r| configure(r));
        assert!(reused.bytes == clean_bytes, "SCIP bytes differ at {step}");
        assert_eq!(reused.snapshot, clean, "facts differ at {step}");
        reused.indexed
    }
}

struct Reused {
    indexed: Vec<String>,
    snapshot: AnalysisSnapshot,
    bytes: Vec<u8>,
}

const ALL: [&str; 4] = [".", "a", "b", "c"];

fn unchanged() -> Vec<String> {
    Vec::new()
}

#[test]
fn an_edit_misses_the_root_and_the_roots_that_depend_on_it() {
    let v = vault();
    // The first run holds the clean run and the same run: a second run with no change reuses all.
    let cold = v.reuse("cold", |_| {});
    assert_eq!(cold.indexed, ALL);
    let same = v.reuse("same", |_| {});
    assert_eq!(same.indexed, unchanged());
    let (_, clean, clean_bytes) = v.run("clean", |_| {});
    assert!(cold.bytes == clean_bytes && same.bytes == clean_bytes);
    assert_eq!(cold.snapshot, clean);
    assert_eq!(same.snapshot, clean);

    // An edit in the leaf `a`: only `a` misses. Nothing depends on `a`.
    write(
        &v.root("a"),
        "src/pkga/main.py",
        "from pkgb.core import Base, helper\n\nclass Child(Base):\n    pass\n\nChild().stop()\nhelper()\nhelper()\n",
    );
    assert_eq!(v.check("leaf", |_| {}), ["a"]);

    // An edit in `b`: `a` depends on `b`, so `a` misses too. The rename of `stop` loses a target.
    write(
        &v.root("b"),
        "src/pkgb/core.py",
        "class Base:\n    def halt(self):\n        return None\n\ndef helper():\n    return 1\n",
    );
    assert_eq!(v.check("dependency", |_| {}), ["a", "b"]);

    // An edit in the file of the vault root: the roots keep their saved output.
    write(&v.vault, "tool.py", "def tool():\n    return 1\n");
    assert_eq!(v.check("top", |_| {}), ["."]);
}

#[test]
fn a_manifest_or_a_path_change_misses_every_root() {
    let v = vault();
    v.reuse("cold", |_| {});

    // A manifest change anywhere changes the project model of every root.
    write(
        &v.root("c"),
        "pyproject.toml",
        "[project]\nname = \"pkgc\"\nversion = \"2\"\n",
    );
    assert_eq!(v.check("manifest", |_| {}), ALL);

    // A file added. The list of paths feeds the project model, so every root misses.
    write(
        &v.root("c"),
        "src/pkgc/more.py",
        "def more():\n    return 4\n",
    );
    assert_eq!(v.check("added", |_| {}), ALL);

    // A file deleted.
    fs::remove_file(v.root("c").join("src/pkgc/more.py")).unwrap();
    assert_eq!(v.check("deleted", |_| {}), ALL);
}

#[test]
fn a_new_root_or_new_resolve_limits_miss_every_root() {
    let v = vault();
    v.reuse("cold", |_| {});

    // A root added.
    write(
        &v.root("d"),
        "pyproject.toml",
        "[project]\nname = \"pkgd\"\n",
    );
    write(&v.root("d"), "src/pkgd/mod.py", "def d():\n    return 5\n");
    write(
        &v.vault,
        ".loci/vault.toml",
        &vault_toml(&v.base, &["a", "b", "c", "d"]),
    );
    let with_d = [".", "a", "b", "c", "d"];
    assert_eq!(v.check("root-added", |_| {}), with_d);

    // A change of the resolve limits changes what a search finds, so every root misses. A run
    // with the same limits then reuses all of them.
    let limited = |r: &mut IndexRequest| r.resolve_limits.max_work = 5;
    assert_eq!(v.check("limits", limited), with_d);
    assert_eq!(v.check("limits-same", limited), unchanged());
}

#[test]
fn reuse_is_off_by_default_and_without_a_cache() {
    let v = vault();
    let (report, snapshot, bytes) = v.run("off", |r| r.graph_cache = Some(v.cache.clone()));
    assert!(!report.root_reuse_enabled);
    assert!(report.root_reuse.is_empty());
    // The option with no cache file indexes every root and gives the same output.
    let (report, with, with_bytes) = v.run("no-cache", |r| r.reuse_unchanged_roots = true);
    assert!(report.root_reuse_enabled);
    assert_eq!(report.root_reuse_hits(), 0);
    assert_eq!(report.root_reuse_misses(), 4);
    assert_eq!(snapshot, with);
    assert!(bytes == with_bytes);
    assert!(
        report
            .to_string()
            .contains("roots: 0 reused, 4 indexed\nroot .: indexed")
    );
}
