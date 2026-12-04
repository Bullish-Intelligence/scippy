//! `reuse_unchanged_roots`: a run that takes the saved output of an unchanged root gives the same
//! SCIP bytes and the same facts as a clean run.
//!
//! The vault has three roots. The root `a` depends on the root `b` through its `pyproject.toml`.
//! The root `c` stands alone. One Python file lies in the vault root, outside every root.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{AnalysisResult, IndexReport, IndexRequest, PreparedWorkspace, analyze};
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
    ) -> (IndexReport, AnalysisResult, Vec<u8>) {
        let output = self.base.join(format!("state/{name}.scip"));
        let mut request = IndexRequest::new(&self.vault, &output);
        request.jobs = 4;
        configure(&mut request);
        let snapshot = PreparedWorkspace::new(&request, &[&PythonPack, &LociPack])
            .and_then(|workspace| analyze(&workspace, None))
            .unwrap();
        let report = snapshot.report().clone();
        let bytes = snapshot.encode_scip().unwrap();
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
    snapshot: AnalysisResult,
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

/// Set the text of a file below the root `name`.
fn put(v: &Vault, name: &str, path: &str, text: &str) {
    write(&v.root(name), path, text);
}

/// The vault settings with the extra text after the header and before the roots.
fn set_vault(v: &Vault, names: &[&str], extra: &str) {
    let text = vault_toml(&v.base, names);
    let (head, roots) = text.split_once("[[root]]").unwrap();
    let text = format!("{head}{extra}\n[[root]]{roots}");
    write(&v.vault, ".loci/vault.toml", &text);
}

#[test]
fn a_change_in_an_unrelated_root_keeps_the_other_roots() {
    let v = vault();
    assert_eq!(v.check("cold", |_| {}), ALL);

    // A manifest change that no value of the project model shows: a new version. Every root hits.
    put(
        &v,
        "c",
        "pyproject.toml",
        "[project]\nname = \"pkgc\"\nversion = \"2\"\n",
    );
    assert_eq!(v.check("manifest-version", |_| {}), unchanged());

    // A manifest change that renames `c`. The wheel folder of `c` is gone, so `c` provides no
    // file. Nothing depends on `c`, so every root hits.
    put(
        &v,
        "c",
        "pyproject.toml",
        "[project]\nname = \"pkgc2\"\nversion = \"2\"\n",
    );
    assert_eq!(v.check("manifest-rename", |_| {}), unchanged());

    // A file added in `c`. The file indexes of the later files move, and the other roots hit.
    put(&v, "c", "src/pkgc/more.py", "def more():\n    return 4\n");
    assert_eq!(v.check("added", |_| {}), ["c"]);

    // A file deleted in `c`.
    fs::remove_file(v.root("c").join("src/pkgc/more.py")).unwrap();
    assert_eq!(v.check("deleted", |_| {}), ["c"]);

    // A file added outside every root.
    write(&v.vault, "more.py", "def more():\n    return 6\n");
    assert_eq!(v.check("top-added", |_| {}), ["."]);

    // A file in `b` that `b` does not provide: a test. `a` depends on `b`, and it does not load
    // the file, so `a` hits.
    put(&v, "b", "tests/test_core.py", "def test():\n    return 7\n");
    assert_eq!(v.check("not-provided", |_| {}), ["b"]);

    // A new root that no dependency names. Only the new root indexes.
    put(&v, "d", "pyproject.toml", "[project]\nname = \"pkgd\"\n");
    put(&v, "d", "src/pkgd/mod.py", "def d():\n    return 5\n");
    set_vault(&v, &["a", "b", "c", "d"], "");
    assert_eq!(v.check("root-added", |_| {}), ["d"]);
}

#[test]
fn a_change_in_the_closure_or_a_shadow_misses_the_affected_roots() {
    let v = vault();
    v.check("cold", |_| {});

    // A file that `a` loads from `b` is added: `a` misses with `b`.
    put(&v, "b", "src/pkgb/extra.py", "def extra():\n    return 8\n");
    assert_eq!(v.check("provided", |_| {}), ["a", "b"]);
    fs::remove_file(v.root("b").join("src/pkgb/extra.py")).unwrap();
    assert_eq!(v.check("provided-deleted", |_| {}), ["a", "b"]);

    // A new package `core/` shadows `core.py` in `b`. `a` loads `core.py`, so `a` misses too.
    put(&v, "b", "src/pkgb/core/__init__.py", "");
    assert_eq!(v.check("shadow", |_| {}), ["a", "b"]);
    fs::remove_file(v.root("b").join("src/pkgb/core/__init__.py")).unwrap();
    assert_eq!(v.check("shadow-gone", |_| {}), ["a", "b"]);

    // A shadow in `c` misses `c` only.
    put(&v, "c", "src/pkgc/util/__init__.py", "");
    assert_eq!(v.check("shadow-leaf", |_| {}), ["c"]);
}

#[test]
fn a_shadow_in_a_transitive_dependency_misses_every_root_that_loads_the_shadowed_file() {
    let v = vault();
    // `a` depends on `b`, and `b` now depends on `c`. So `a` loads files of `b` and of `c`.
    put(
        &v,
        "b",
        "pyproject.toml",
        "[project]\nname = \"pkgb\"\ndependencies = [\"pkgc\"]\n",
    );
    put(
        &v,
        "b",
        "src/pkgb/core.py",
        "from pkgc.util import util\n\nclass Base:\n    def stop(self):\n        return None\n\ndef helper():\n    return util()\n",
    );
    v.check("cold", |_| {});
    assert_eq!(v.check("same", |_| {}), unchanged());

    // A package `util/` in `c` shadows `util.py`. `a` and `b` load `util.py` from `c`, so all
    // three roots miss, and the output equals a clean run.
    put(
        &v,
        "c",
        "src/pkgc/util/__init__.py",
        "def util():\n    return 9\n",
    );
    assert_eq!(v.check("shadow", |_| {}), ["a", "b", "c"]);

    // A shadow of a file that `c` does not provide, a test file. Only `c` misses.
    put(&v, "c", "tests/helper.py", "def helper():\n    return 1\n");
    put(&v, "c", "tests/helper/__init__.py", "");
    assert_eq!(v.check("test-shadow", |_| {}), ["c"]);
}

#[test]
fn a_change_of_a_resolver_global_or_a_dependency_edge_misses_the_affected_roots() {
    let v = vault();
    v.check("cold", |_| {});

    // A package file above the source folder changes no value for `a`: the manifest of `b` fixes
    // its import root. Only the new file of `b` misses `b`.
    put(&v, "b", "src/__init__.py", "");
    assert_eq!(v.check("init-above", |_| {}), ["b"]);
    fs::remove_file(v.root("b").join("src/__init__.py")).unwrap();
    assert_eq!(v.check("init-above-gone", |_| {}), ["b"]);

    // A manifest edit in `b` moves its import root. The resolver global changes for each file of
    // `b`, so `a` misses too, though no file of `b` changed.
    put(
        &v,
        "b",
        "pyproject.toml",
        "[project]\nname = \"pkgb\"\n[tool.hatch.build.targets.wheel]\npackages = [\"src\"]\n",
    );
    assert_eq!(v.check("globals", |_| {}), ["a", "b"]);
    put(&v, "b", "pyproject.toml", "[project]\nname = \"pkgb\"\n");
    assert_eq!(v.check("globals-gone", |_| {}), ["a", "b"]);

    // A manifest edit that adds a dependency edge from `c` to `b`: `c` misses.
    put(
        &v,
        "c",
        "pyproject.toml",
        "[project]\nname = \"pkgc\"\ndependencies = [\"pkgb\"]\n",
    );
    assert_eq!(v.check("edge-added", |_| {}), ["c"]);

    // An edit in `b` now misses `a` and `c`.
    put(
        &v,
        "b",
        "src/pkgb/core.py",
        "class Base:\n    def stop(self):\n        return None\n\ndef helper():\n    return 2\n",
    );
    assert_eq!(v.check("edge-edit", |_| {}), ["a", "b", "c"]);

    // The edge goes away again: `c` misses, the others hit.
    put(&v, "c", "pyproject.toml", "[project]\nname = \"pkgc\"\n");
    assert_eq!(v.check("edge-removed", |_| {}), ["c"]);
}

#[test]
fn a_name_collision_or_an_alias_misses_the_roots_that_depend_on_the_name() {
    let v = vault();
    v.check("cold", |_| {});

    // A new root `d` names itself `pkgb`. The dependency `pkgb` of `a` now names two roots, so
    // `a` loses the link and misses. `b` and `c` hit. `d` is new.
    put(&v, "d", "pyproject.toml", "[project]\nname = \"pkgb\"\n");
    put(&v, "d", "src/pkgb/mod.py", "def d():\n    return 5\n");
    set_vault(&v, &["a", "b", "c", "d"], "");
    assert_eq!(v.check("collision", |_| {}), ["a", "d"]);

    // An alias settles the name for `b`. `a` loads `b` again. Nothing else changes.
    set_vault(
        &v,
        &["a", "b", "c", "d"],
        "[dependency_aliases]\npkgb = \"b\"\n",
    );
    assert_eq!(v.check("alias-b", |_| {}), ["a"]);

    // The same alias again: every root hits.
    assert_eq!(v.check("alias-same", |_| {}), unchanged());

    // The alias moves to `d`. `a` loads `d`, not `b`.
    set_vault(
        &v,
        &["a", "b", "c", "d"],
        "[dependency_aliases]\npkgb = \"d\"\n",
    );
    assert_eq!(v.check("alias-d", |_| {}), ["a"]);

    // An alias for a name that no root declares changes no closure: every root hits.
    set_vault(
        &v,
        &["a", "b", "c", "d"],
        "[dependency_aliases]\npkgb = \"d\"\nunused = \"c\"\n",
    );
    assert_eq!(v.check("alias-unused", |_| {}), unchanged());

    // The alias goes away: the collision returns, and `a` loses the link.
    set_vault(&v, &["a", "b", "c", "d"], "");
    assert_eq!(v.check("alias-removed", |_| {}), ["a"]);

    // The root `d` goes away: `a` loads `b` again.
    set_vault(&v, &["a", "b", "c"], "");
    assert_eq!(v.check("collision-gone", |_| {}), ["a"]);
}

#[test]
fn new_resolve_limits_miss_every_root() {
    let v = vault();
    v.reuse("cold", |_| {});

    // A change of the resolve limits changes what a search finds, so every root misses. A run
    // with the same limits then reuses all of them.
    let limited = |r: &mut IndexRequest| r.resolve_limits.max_work = 5;
    assert_eq!(v.check("limits", limited), ALL);
    assert_eq!(v.check("limits-same", limited), unchanged());
}

#[test]
fn reuse_is_on_with_a_cache_and_off_with_no_cache_or_the_opt_out() {
    let v = vault();
    // The default request has reuse on. With no cache file, no root is saved or reused.
    let (report, clean, clean_bytes) = v.run("no-cache", |_| {});
    assert!(!report.root_reuse_enabled);
    assert!(report.root_reuse.is_empty());
    assert!(!report.to_string().contains("roots:"));
    // The option set on, with no cache file, gives the same.
    let (report, with, with_bytes) = v.run("no-cache-on", |r| r.reuse_unchanged_roots = true);
    assert!(!report.root_reuse_enabled);
    assert!(report.root_reuse.is_empty());
    assert_eq!(clean, with);
    assert!(clean_bytes == with_bytes);

    // The opt-out with a cache file: every run indexes every root.
    for step in ["opt-out", "opt-out-again"] {
        let (report, snapshot, bytes) = v.run(step, |r| {
            r.graph_cache = Some(v.cache.clone());
            r.reuse_unchanged_roots = false;
        });
        assert!(!report.root_reuse_enabled);
        assert!(report.root_reuse.is_empty());
        assert_eq!(clean, snapshot);
        assert!(clean_bytes == bytes);
    }

    // The default with a cache file: the first run indexes every root, and the next run reuses
    // them all. Nothing sets the option.
    let (report, snapshot, bytes) = v.run("default", |r| r.graph_cache = Some(v.cache.clone()));
    assert!(report.root_reuse_enabled);
    assert_eq!(report.root_reuse_hits(), 0);
    assert_eq!(report.root_reuse_misses(), 4);
    assert!(
        report
            .to_string()
            .contains("roots: 0 reused, 4 indexed\nroot .: indexed")
    );
    assert_eq!(clean, snapshot);
    assert!(clean_bytes == bytes);
    let (report, snapshot, bytes) = v.run("default-warm", |r| {
        r.graph_cache = Some(v.cache.clone());
    });
    assert_eq!(report.root_reuse_hits(), 4);
    assert_eq!(report.root_reuse_misses(), 0);
    assert_eq!(clean, snapshot);
    assert!(clean_bytes == bytes);
}

#[test]
fn the_default_output_equals_the_output_of_a_run_with_reuse_off() {
    let v = vault();
    let off = |r: &mut IndexRequest| {
        r.graph_cache = Some(v.cache.clone());
        r.reuse_unchanged_roots = false;
    };
    let on = |r: &mut IndexRequest| r.graph_cache = Some(v.cache.clone());
    let (_, off_snapshot, off_bytes) = v.run("off", off);
    // A cold run, a warm run with every root reused, and a warm run after an edit.
    let (cold, snapshot, bytes) = v.run("on-cold", on);
    assert_eq!(cold.root_reuse_hits(), 0);
    assert_eq!(snapshot, off_snapshot);
    assert!(bytes == off_bytes, "SCIP bytes differ in the cold run");
    let (warm, snapshot, bytes) = v.run("on-warm", on);
    assert_eq!(warm.root_reuse_hits(), 4);
    assert_eq!(snapshot, off_snapshot);
    assert!(bytes == off_bytes, "SCIP bytes differ in the warm run");

    write(
        &v.root("b"),
        "src/pkgb/core.py",
        "class Base:\n    def halt(self):\n        return None\n\ndef helper():\n    return 1\n",
    );
    let (_, off_snapshot, off_bytes) = v.run("off-edit", off);
    let (edit, snapshot, bytes) = v.run("on-edit", on);
    assert_eq!(edit.root_reuse_misses(), 2);
    assert_eq!(snapshot, off_snapshot);
    assert!(bytes == off_bytes, "SCIP bytes differ after an edit");
}
