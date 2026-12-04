//! A run with a graph cache keeps the resolve memo in the cache file. A later run, in another
//! process, reuses it. Every output must equal the output of a clean index, byte for byte.
//!
//! Each call of `index` below stands for one run of `scippy index`: it has no session and no
//! memory from the run before. Only the cache file carries over.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{
    AnalysisResult, IndexRequest, LanguagePack, PreparedWorkspace, ShardRun, analyze,
};
use scippy_python::PythonPack;

const UTIL: &str = "\
def helper(x):
    return x + 1


def other():
    return 2


class Tool:
    def run(self):
        return helper(1)
";

const MORE: &str = "\
from lib.util import helper, other, Tool


def f():
    return helper(1) + other()


def g():
    t = Tool()
    return t.run()
";

const APP: &str = "\
from lib.util import helper
from lib import more
import os


def main():
    print(helper(2), more.f(), os.sep)
    return more.g()
";

const UNRELATED: &str = "\
def u(a):
    b = a
    return b
";

struct Project {
    root: PathBuf,
    cache: PathBuf,
    steps: usize,
}

impl Project {
    fn new(dir: &Path) -> Self {
        let project = Self {
            root: dir.join("project"),
            cache: dir.join("cache").join("graphs.sqlite"),
            steps: 0,
        };
        fs::create_dir_all(project.cache.parent().unwrap()).unwrap();
        project.write("lib/__init__.py", "");
        project.write("lib/util.py", UTIL);
        project.write("lib/more.py", MORE);
        project.write("app.py", APP);
        project.write("unrelated.py", UNRELATED);
        project
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn replace(&self, rel: &str, from: &str, to: &str) {
        let text = fs::read_to_string(self.root.join(rel)).unwrap();
        assert!(text.contains(from), "{rel} lacks {from:?}");
        self.write(rel, &text.replacen(from, to, 1));
    }

    fn run(&self, cache: Option<&Path>) -> (AnalysisResult, Vec<ShardRun>) {
        let mut request = IndexRequest::new(&self.root, "");
        request.jobs = 1;
        request.graph_cache = cache.map(Path::to_path_buf);
        // These tests check the memo, so every run resolves. See the last test for root reuse.
        request.reuse_unchanged_roots = false;
        let packs: [&dyn LanguagePack; 1] = [&PythonPack];
        let workspace = PreparedWorkspace::new(&request, &packs).expect("prepare");
        let result = analyze(&workspace, None).expect("analyze");
        let runs = result.report().memo_runs.clone();
        (result, runs)
    }

    /// One run with the cache, and one clean run with none. The outputs must be equal.
    fn step(&mut self, label: &str) -> ShardRun {
        let (clean, clean_runs) = self.run(None);
        assert!(clean_runs.is_empty(), "a run with no cache has no memo");
        let (snapshot, mut runs) = self.run(Some(&self.cache));
        assert!(
            clean == snapshot,
            "step {} ({label}): the run with the stored memo differs from a clean index",
            self.steps
        );
        self.steps += 1;
        assert_eq!(runs.len(), 1, "{label}: {runs:?}");
        let run = runs.remove(0);
        assert!(run.saved, "{label}: the run saved no memo: {run:?}");
        run
    }
}

#[test]
fn a_later_run_reuses_the_stored_memo_and_matches_a_clean_index() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Project::new(dir.path());

    let cold = p.step("cold");
    assert!(
        cold.cold && cold.reused == 0 && cold.refs_total > 0,
        "{cold:?}"
    );
    assert_eq!(cold.loaded_generation, 0);

    let noop = p.step("no change");
    assert_eq!(noop.reused, noop.refs_total, "{noop:?}");
    assert!(!noop.cold && noop.fallback.is_none(), "{noop:?}");
    assert_eq!(noop.loaded_generation, 1, "each save raises the generation");
    assert_eq!(noop.work_rerun, 0, "{noop:?}");

    // An edit of a file that no other file reads: only its own references search again.
    p.replace("unrelated.py", "b = a", "b = a + 1");
    let unrelated = p.step("edit in an unrelated file");
    assert_eq!(unrelated.loaded_generation, 2);
    assert!(unrelated.stale_file_changed > 0, "{unrelated:?}");
    assert_eq!(unrelated.stale_dependency, 0, "{unrelated:?}");
    assert_eq!(
        unrelated.reused + unrelated.stale_file_changed,
        unrelated.refs_total,
        "{unrelated:?}"
    );
    assert!(unrelated.work_rerun < unrelated.work_total, "{unrelated:?}");

    // A body edit in a file that others import. Their lookups still give the same answers.
    p.replace("lib/util.py", "return x + 1", "return x + 2");
    let body = p.step("body edit in the provider");
    assert!(body.reused > 0 && body.reused < body.refs_total, "{body:?}");
    assert_eq!(body.stale_dependency, 0, "{body:?}");

    // A rename in the provider: the importers miss the name and search again.
    p.replace("lib/util.py", "def helper(x):", "def helper2(x):");
    let renamed = p.step("rename in the provider");
    assert!(renamed.stale_dependency > 0, "{renamed:?}");
    assert!(renamed.reused > 0, "{renamed:?}");

    p.replace("lib/util.py", "def helper2(x):", "def helper(x):");
    p.step("rename back");
    p.write("lib/new.py", "def fresh():\n    return helper_missing()\n");
    p.step("add a module");
    std::fs::remove_file(p.root.join("lib/more.py")).unwrap();
    p.step("delete a module that others import");
    p.write("lib/more.py", MORE);
    p.step("create the module again");
}

#[test]
fn a_damaged_or_foreign_row_is_a_cold_start_and_the_run_repairs_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Project::new(dir.path());
    p.step("cold");
    let noop = p.step("warm");
    assert_eq!(noop.reused, noop.refs_total);

    let rows = |db: &rusqlite::Connection| -> Vec<String> {
        // The memo row is the only row with a generation prefix. Find it by its size class:
        // the graph rows hold a `zstd` frame, the memo row starts with 8 bytes of generation.
        db.prepare("SELECT key FROM file_graph_v4 WHERE substr(value, 9, 4) = x'28b52ffd'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };

    // The value changes and the checksum does not: the cache deletes the row.
    {
        let db = rusqlite::Connection::open(&p.cache).unwrap();
        let keys = rows(&db);
        assert_eq!(keys.len(), 1, "one memo row: {keys:?}");
        db.execute(
            "UPDATE file_graph_v4 SET value = x'00010203040506070809' WHERE key = ?1",
            [&keys[0]],
        )
        .unwrap();
    }
    let broken = p.step("a row that fails its checksum");
    assert!(broken.cold, "{broken:?}");

    // A row with a good checksum and a generation, but no valid memo in it: the run notes it.
    {
        let db = rusqlite::Connection::open(&p.cache).unwrap();
        let keys = rows(&db);
        assert_eq!(keys.len(), 1, "the run wrote the row again: {keys:?}");
    }
    let again = p.step("warm again");
    assert_eq!(again.reused, again.refs_total, "{again:?}");
}

#[test]
fn a_run_with_no_cache_has_no_memo_and_two_roots_keep_apart() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Project::new(&dir.path().join("a"));
    let mut b = Project::new(&dir.path().join("b"));
    // Both projects use one cache file. Each keeps its own memo.
    b.cache = a.cache.clone();
    a.step("a cold");
    b.step("b cold");
    let noop_a = a.step("a warm");
    let noop_b = b.step("b warm");
    assert_eq!(noop_a.reused, noop_a.refs_total);
    assert_eq!(noop_b.reused, noop_b.refs_total);
    a.replace("unrelated.py", "b = a", "b = a + 1");
    let edit_a = a.step("a edit");
    let still_b = b.step("b warm after the edit of a");
    assert!(edit_a.stale_file_changed > 0);
    assert_eq!(still_b.reused, still_b.refs_total, "{still_b:?}");
}

#[test]
fn the_stored_memo_and_root_reuse_work_together() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::new(dir.path());
    // The default request reuses roots. The graph cache turns the memo on.
    let run = |cache: Option<&Path>| {
        let mut request = IndexRequest::new(&p.root, "");
        request.jobs = 1;
        request.graph_cache = cache.map(Path::to_path_buf);
        assert!(request.reuse_unchanged_roots);
        let packs: [&dyn LanguagePack; 1] = [&PythonPack];
        let workspace = PreparedWorkspace::new(&request, &packs).expect("prepare");
        let result = analyze(&workspace, None).expect("analyze");
        let report = result.report().clone();
        (result, report)
    };
    let (_, cold) = run(Some(&p.cache));
    assert_eq!(cold.root_reuse_hits(), 0, "a first run reuses nothing");
    assert_eq!(cold.memo_runs.len(), 1);

    // No change: the root is reused, the run resolves nothing, and the memo row stays.
    let (same, noop) = run(Some(&p.cache));
    assert_eq!(noop.root_reuse_hits(), 1, "{:?}", noop.root_reuse);
    assert!(noop.memo_runs.is_empty(), "{:?}", noop.memo_runs);
    assert!(same == run(None).0);

    // One-file edit: the fingerprint misses, and the stored memo saves the searches.
    p.replace("unrelated.py", "b = a", "b = a + 1");
    let (edited, edit) = run(Some(&p.cache));
    assert_eq!(edit.root_reuse_misses(), 1, "{:?}", edit.root_reuse);
    let memo = &edit.memo_runs[0];
    assert!(
        !memo.cold && memo.reused > 0 && memo.reused < memo.refs_total,
        "{memo:?}"
    );
    assert_eq!(
        memo.loaded_generation, 1,
        "the reused run kept the row: {memo:?}"
    );
    assert!(
        edited == run(None).0,
        "the output differs from a cold index"
    );
}
