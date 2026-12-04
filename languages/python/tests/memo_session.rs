//! A `Session` reuses resolution results. Every reuse must equal a clean index, byte for byte.
//!
//! Each step edits a project. Then it runs three indexes:
//! - a clean index with no session,
//! - a session index, which reuses results of the earlier steps,
//! - an audit session index, which also searches every reference again and compares the search
//!   with the decision of the memo.
//!
//! The step compares the snapshots, including the SCIP bytes. It fails on a wrong reuse.
//! The small fixture tests run in the fast gate. The rich and mypy tests are slow tests.
//! They read a corpus from `SCIPPY_RICH_ROOT` and `SCIPPY_MYPY_ROOT`, and they skip a corpus
//! that is missing.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use scippy_core::{
    Analysis, AnalysisResult, BindingRules, Dialect, ExtractionSpec, IndexMode, IndexRequest,
    LanguagePack, Manifest, Package, ProjectModel, ProjectRelativePath, ResolveLimits, Session,
    ShardRun, index,
};
use scippy_python::PythonPack;

// ---- the harness ----

/// The sums of the shard runs of one index call.
#[derive(Default, Debug)]
struct Totals {
    refs: usize,
    reused: usize,
    unsound: usize,
    cold: bool,
    fallback: Option<String>,
}

fn totals(runs: &[ShardRun]) -> Totals {
    let mut t = Totals::default();
    for r in runs {
        t.refs += r.refs_total;
        t.reused += r.reused;
        t.unsound += r.audit_unsound;
        t.cold |= r.cold;
        if r.fallback.is_some() {
            t.fallback = r.fallback.clone();
        }
    }
    t
}

fn describe_diff(clean: &AnalysisResult, other: &AnalysisResult) -> String {
    let mut out = Vec::new();
    if clean.encode_scip().unwrap() != other.encode_scip().unwrap() {
        out.push("the SCIP bytes differ".to_string());
    }
    if clean.references().len() != other.references().len() {
        out.push(format!(
            "reference count {} against {}",
            clean.references().len(),
            other.references().len()
        ));
    }
    if let Some((x, y)) = clean
        .references()
        .iter()
        .zip(other.references())
        .find(|(x, y)| x != y)
    {
        out.push(format!(
            "first reference: clean {x:.300?}, session {y:.300?}"
        ));
    }
    if clean.bounded_references() != other.bounded_references() {
        out.push("the bounded counts differ".to_string());
    }
    if clean.diagnostics() != other.diagnostics() {
        out.push("the diagnostics differ".to_string());
    }
    if out.is_empty() {
        out.push("another field differs".to_string());
    }
    out.join("; ")
}

/// A project that changes step by step, and the sessions that follow it.
struct Case {
    name: String,
    root: PathBuf,
    packs: Vec<Arc<dyn LanguagePack>>,
    /// The plain session. A case can leave it out to save time.
    session: Option<Session>,
    /// The audit session. A case can leave it out to save time.
    audit: Option<Session>,
    jobs: usize,
    limits: ResolveLimits,
    cache: Option<PathBuf>,
    steps: usize,
}

impl Case {
    fn new(name: &str, root: &Path) -> Self {
        Self {
            name: name.to_string(),
            root: root.to_path_buf(),
            packs: vec![Arc::new(PythonPack)],
            session: Some(Session::new()),
            audit: Some(Session::audited()),
            jobs: 1,
            limits: ResolveLimits::default(),
            cache: None,
            steps: 0,
        }
    }

    fn request(&self) -> IndexRequest {
        let mut request = IndexRequest::new(&self.root, "");
        request.jobs = self.jobs;
        request.graph_cache = self.cache.clone();
        request.resolve_limits = self.limits;
        request
    }

    /// Index the project three ways, compare, and return the totals of the session run.
    fn step(&mut self, label: &str) -> Totals {
        let request = self.request();
        let owned = self.packs.clone();
        let packs: Vec<&dyn LanguagePack> = owned.iter().map(|p| &**p).collect();
        let clean = index(&request, &packs, IndexMode::SnapshotOnly)
            .expect("clean index")
            .snapshot
            .unwrap();
        let at = format!("{} step {} ({label})", self.name, self.steps);
        let mut memo_totals: Option<Totals> = None;
        if let Some(session) = &mut self.session {
            let out = session
                .index(&request, &packs, IndexMode::SnapshotOnly)
                .expect("session index");
            let snapshot = out.snapshot.unwrap();
            memo_totals = Some(totals(&session.take_runs()));
            assert!(
                clean == snapshot,
                "{at}: the session index differs from the clean index: {}",
                describe_diff(&clean, &snapshot)
            );
        }
        if let Some(audit) = &mut self.audit {
            let out = audit
                .index(&request, &packs, IndexMode::SnapshotOnly)
                .expect("audit index");
            let snapshot = out.snapshot.unwrap();
            let audit_totals = totals(&audit.take_runs());
            assert!(
                clean == snapshot,
                "{at}: the audit index differs from the clean index: {}",
                describe_diff(&clean, &snapshot)
            );
            assert_eq!(
                audit_totals.unsound, 0,
                "{at}: the audit found a wrong reuse"
            );
            if let Some(memo) = &memo_totals {
                assert_eq!(
                    audit_totals.reused, memo.reused,
                    "{at}: the audit session and the session decide alike"
                );
            }
            memo_totals.get_or_insert(audit_totals);
        }
        self.steps += 1;
        memo_totals.expect("a case needs a session or an audit session")
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root.join(rel)).unwrap()
    }

    fn remove(&self, rel: &str) {
        fs::remove_file(self.root.join(rel)).unwrap();
    }

    fn replace(&self, rel: &str, from: &str, to: &str) {
        let text = self.read(rel);
        assert!(text.contains(from), "{rel} lacks {from:?}");
        self.write(rel, &text.replacen(from, to, 1));
    }
}

// ---- the small fixture ----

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

fn small_case(name: &str, dir: &Path) -> Case {
    let case = Case::new(name, dir);
    case.write("lib/__init__.py", "");
    case.write("lib/util.py", UTIL);
    case.write("lib/more.py", MORE);
    case.write("app.py", APP);
    case.write("unrelated.py", UNRELATED);
    case
}

#[test]
fn small_fixture_edits_match_a_clean_index() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = small_case("small", tmp.path());
    let cold = s.step("cold");
    assert!(cold.cold && cold.reused == 0, "{cold:?}");
    let noop = s.step("no change");
    assert!(noop.refs > 0 && noop.reused == noop.refs, "{noop:?}");
    s.replace(
        "lib/util.py",
        "def helper(x):",
        "# a comment\ndef helper(x):",
    );
    let comment = s.step("comment-only edit in the provider");
    assert!(comment.reused > 0, "{comment:?}");
    s.replace("lib/util.py", "return x + 1", "return x + 2");
    s.step("body edit, same structure");
    s.replace("lib/util.py", "return x + 2", "y = x\n    return y + 2");
    s.step("new statement in the body of helper");
    s.replace("lib/util.py", "def helper(x):", "def helper(x, y=0):");
    s.step("helper gets a parameter");
    s.replace("lib/util.py", "def helper(x, y=0):", "def helper2(x, y=0):");
    s.step("rename in the provider only: importers miss");
    s.replace("lib/util.py", "def helper2(x, y=0):", "def helper(x, y=0):");
    s.step("rename back: a missing candidate returns");
    s.replace("lib/util.py", "def helper(x, y=0):", "def helper(x):");
    s.replace("lib/more.py", "helper", "helper3");
    s.replace("lib/util.py", "def helper(x):", "def helper3(x):");
    s.step("rename in the provider and one importer");
    s.write(
        "lib/util.py",
        &s.read("lib/util.py").replace("helper3", "helper"),
    );
    s.write(
        "lib/more.py",
        &s.read("lib/more.py").replace("helper3", "helper"),
    );
    s.step("rename reverted everywhere");
    s.write(
        "lib/util.py",
        &format!("{}\n\ndef extra():\n    return 3\n", s.read("lib/util.py")),
    );
    s.step("add a function at the end of the provider");
    s.write("lib/new.py", "def fresh():\n    return helper_missing()\n");
    s.step("add a module");
    s.replace("lib/util.py", "def other():\n    return 2\n", "");
    s.step("delete a function that an importer uses");
    s.remove("lib/more.py");
    s.step("delete a module that an importer uses");
    s.write(
        "lib/more.py",
        &MORE.replace("other, ", "").replace(" + other()", ""),
    );
    s.step("create the module again");
    s.write(
        "lib/more.py",
        &format!("{}\n\ndef helper():\n    return 0\n", s.read("lib/more.py")),
    );
    s.step("a local def shadows an import");
    s.write(
        "app.py",
        &format!("{}\n\ndef print(*a):\n    return None\n", s.read("app.py")),
    );
    s.step("a def shadows a builtin");
    s.write(
        "user.py",
        "from lib.missing import thing\n\n\ndef v():\n    return thing()\n",
    );
    s.step("import of a missing module");
    s.write("lib/missing.py", "def thing():\n    return 1\n");
    s.step("the missing module appears");
    s.remove("lib/missing.py");
    s.step("the module disappears again");
    s.write("lib/alt.py", "def helper(x):\n    return -x\n");
    s.replace(
        "lib/more.py",
        "from lib.util import helper, Tool",
        "from lib.alt import helper\nfrom lib.util import Tool",
    );
    s.step("an import takes helper from another module");
    s.replace(
        "app.py",
        "from lib.util import helper",
        "from lib.alt import helper",
    );
    s.step("the same change in app.py");
    s.write("lib/__init__.py", "from lib.util import Tool\n");
    s.step("the package init gains a re-export");
    s.write("unrelated.py", &UNRELATED.replace("b = a", "b = a + 1"));
    let unrelated = s.step("edit in an unrelated file");
    assert!(unrelated.reused > 0, "{unrelated:?}");
}

#[test]
fn a_limit_change_and_a_new_root_drop_the_memo() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = small_case("limits", tmp.path());
    s.audit = None;
    s.step("cold");
    s.step("no change");
    // The limit is an input of the memo. A change drops the memo of the shard.
    let mut small = ResolveLimits::default();
    small.max_work = 40;
    s.limits = small;
    let dropped = s.step("max_work 40: many bounded references");
    assert!(
        dropped.fallback.is_some() && dropped.reused == 0,
        "{dropped:?}"
    );
    let same = s.step("no change at the new limit");
    assert_eq!(same.reused, same.refs, "{same:?}");
    s.limits = ResolveLimits::default();
    let back = s.step("limit back to the default");
    assert!(back.fallback.is_some() && back.reused == 0, "{back:?}");
    // A new root set drops every memo.
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(other.path().join("b.py"), "from a import a\n\n\nx = a()\n").unwrap();
    s.root = other.path().to_path_buf();
    let fresh = s.step("a new root");
    assert_eq!(fresh.reused, 0, "{fresh:?}");
}

#[test]
fn parallel_resolve_threads_match_a_clean_index() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = small_case("parallel", tmp.path());
    s.jobs = 4;
    s.step("cold");
    s.replace("lib/util.py", "def helper(x):", "def helper(x, y=0):");
    s.step("signature edit");
    s.write(
        "lib/util.py",
        &s.read("lib/util.py").replace("def other", "def other2"),
    );
    s.step("rename");
}

#[test]
fn two_packages_in_one_workspace_match_a_clean_index() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Case::new("monorepo", tmp.path());
    s.write(
        "core/pyproject.toml",
        "[project]\nname = \"corelib\"\nversion = \"1.0\"\n",
    );
    s.write("core/corelib/__init__.py", "");
    s.write(
        "core/corelib/api.py",
        "def compute(x):\n    return x * 2\n\n\nclass Model:\n    def fit(self):\n        return compute(1)\n",
    );
    s.write(
        "app/pyproject.toml",
        "[project]\nname = \"appsvc\"\nversion = \"1.0\"\ndependencies = [\"corelib\"]\n",
    );
    s.write("app/appsvc/__init__.py", "");
    s.write(
        "app/appsvc/main.py",
        "from corelib.api import compute, Model\n\n\ndef run():\n    m = Model()\n    m.fit()\n    return compute(3)\n",
    );
    s.step("cold");
    s.replace("core/corelib/api.py", "return x * 2", "return x * 3");
    s.step("body edit in the dependency");
    s.replace(
        "core/corelib/api.py",
        "def compute(x):",
        "def compute(x, y=1):",
    );
    s.step("signature edit in the dependency");
    s.replace(
        "core/corelib/api.py",
        "def compute(x, y=1):",
        "def compute2(x, y=1):",
    );
    s.step("rename in the dependency");
    s.replace(
        "core/corelib/api.py",
        "def compute2(x, y=1):",
        "def compute(x, y=1):",
    );
    s.step("rename back");
    s.write(
        "app/pyproject.toml",
        "[project]\nname = \"appsvc\"\nversion = \"1.0\"\n",
    );
    s.step("manifest edit: app drops the dependency");
    s.write(
        "app/pyproject.toml",
        "[project]\nname = \"appsvc\"\nversion = \"1.0\"\ndependencies = [\"corelib\"]\n",
    );
    s.step("manifest edit: the dependency returns");
}

// ---- a pack that differs from the Python pack in one input of the memo ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Variant {
    /// The Python pack as it is.
    Same,
    /// The stack graph rules have a new comment line.
    Rules,
    /// The builtins stub has a new line.
    Builtins,
    /// The pack has one more dialect. It has the grammar and the rules of the first one.
    Dialect,
}

/// The Python pack with one input of the memo changed.
struct Tuned(Variant);

impl LanguagePack for Tuned {
    fn id(&self) -> &'static str {
        PythonPack.id()
    }
    fn scip_language(&self) -> &'static str {
        PythonPack.scip_language()
    }
    fn accepts(&self, path: &Path) -> bool {
        PythonPack.accepts(path)
    }
    fn analysis(&self) -> Option<&dyn Analysis> {
        Some(self)
    }
}

impl Analysis for Tuned {
    fn graph_cache_key(&self) -> Option<String> {
        Some(format!("tuned-{:?}", self.0))
    }
    fn grammar(&self) -> tree_sitter::Language {
        PythonPack.grammar()
    }
    fn binding_rules(&self) -> BindingRules {
        let mut rules = PythonPack.binding_rules();
        // The prebuilt graphs of the assets match the original rules only.
        rules.prebuilt_assets = None;
        match self.0 {
            Variant::Rules => {
                let text = format!("{}\n; a changed rule file\n", rules.tsg_source);
                rules.tsg_source = Box::leak(text.into_boxed_str());
            }
            Variant::Builtins => {
                if let Some(builtins) = &mut rules.builtins {
                    let text = format!("{}\n_scippy_memo_probe = 1\n", builtins.source);
                    builtins.source = Box::leak(text.into_boxed_str());
                }
            }
            Variant::Same | Variant::Dialect => {}
        }
        rules
    }
    fn extraction_spec(&self) -> ExtractionSpec {
        PythonPack.extraction_spec()
    }
    fn hierarchy_failure(&self) -> scippy_core::HierarchyFailure {
        PythonPack.hierarchy_failure()
    }
    fn default_package(&self) -> Package {
        PythonPack.default_package()
    }
    fn manifest_name(&self) -> Option<&'static str> {
        PythonPack.manifest_name()
    }
    fn project_model(
        &self,
        root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        PythonPack.project_model(root, files, manifests)
    }
    fn repair_syntax(&self, source: &str) -> Option<String> {
        PythonPack.repair_syntax(source)
    }
    fn extra_dialects(&self) -> Vec<Dialect> {
        if self.0 != Variant::Dialect {
            return Vec::new();
        }
        let rules = PythonPack.binding_rules();
        vec![Dialect {
            grammar: PythonPack.grammar(),
            tsg_path: rules.tsg_path,
            tsg_source: rules.tsg_source,
            query: "",
        }]
    }
}

#[test]
fn a_change_of_rules_builtins_or_dialects_drops_the_memo() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = small_case("fingerprint", tmp.path());
    s.audit = None;
    s.packs = vec![Arc::new(Tuned(Variant::Same))];
    s.step("cold");
    let again = s.step("no change");
    assert_eq!(again.reused, again.refs, "{again:?}");
    for variant in [Variant::Rules, Variant::Builtins, Variant::Dialect] {
        s.packs = vec![Arc::new(Tuned(variant))];
        let dropped = s.step(&format!("{variant:?} changed"));
        assert!(
            dropped.fallback.is_some() && dropped.reused == 0,
            "{variant:?}: {dropped:?}"
        );
        let kept = s.step(&format!("{variant:?}: no change"));
        assert_eq!(kept.reused, kept.refs, "{variant:?}: {kept:?}");
        // An edit after the drop reuses results again.
        s.replace("unrelated.py", "b = a", "b = a + 1");
        let edited = s.step(&format!("{variant:?}: edit"));
        assert!(edited.reused > 0, "{variant:?}: {edited:?}");
        s.replace("unrelated.py", "b = a + 1", "b = a");
        s.packs = vec![Arc::new(Tuned(Variant::Same))];
        let back = s.step(&format!("{variant:?} back to the original"));
        assert!(back.fallback.is_some(), "{variant:?} back: {back:?}");
    }
}

// ---- a rule of the memory: sessions do not share state ----

#[test]
fn a_session_forgets_on_request_and_stays_apart_from_other_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let case = small_case("forget", tmp.path());
    let request = case.request();
    let mut one = Session::new();
    let mut two = Session::new();
    one.index(&request, &[&PythonPack], IndexMode::SnapshotOnly)
        .unwrap();
    assert!(one.retained_bytes() > 0);
    assert_eq!(two.retained_bytes(), 0);
    one.take_runs();
    one.index(&request, &[&PythonPack], IndexMode::SnapshotOnly)
        .unwrap();
    let warm = totals(&one.take_runs());
    assert_eq!(warm.reused, warm.refs);
    two.index(&request, &[&PythonPack], IndexMode::SnapshotOnly)
        .unwrap();
    assert!(totals(&two.take_runs()).cold);
    one.forget();
    assert_eq!(one.retained_bytes(), 0);
    one.index(&request, &[&PythonPack], IndexMode::SnapshotOnly)
        .unwrap();
    assert!(totals(&one.take_runs()).cold);
}

// ---- the rich and mypy corpora: slow tests ----

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The root of a corpus. `None` when the corpus is missing: the test then skips.
fn corpus(var: &str, default_rel: &str) -> Option<PathBuf> {
    let root = std::env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(default_rel)))?;
    if root.is_dir() {
        Some(root)
    } else {
        eprintln!("SKIP: no corpus at {} (set {var})", root.display());
        None
    }
}

fn rich_root() -> Option<PathBuf> {
    corpus(
        "SCIPPY_RICH_ROOT",
        ".local/state/scippy/oracle/corpora/rich/root",
    )
}

fn mypy_root() -> Option<PathBuf> {
    corpus(
        "SCIPPY_MYPY_ROOT",
        ".local/state/scippy/oracle/corpora/mypy/root",
    )
}

/// A copy of a corpus that the test can edit, and a graph cache file. Both are outside the
/// corpus. The folders go away when the value drops.
struct Scratch {
    root: tempfile::TempDir,
    cache: tempfile::TempDir,
}

impl Scratch {
    fn new(corpus: &Path) -> Self {
        let base = std::env::var_os("SCIPPY_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&base).unwrap();
        let root = tempfile::tempdir_in(&base).unwrap();
        copy_tree(corpus, root.path());
        let cache = tempfile::tempdir_in(&base).unwrap();
        Self { root, cache }
    }

    /// A case that runs the audit session only, with `jobs` threads and a graph cache. The audit
    /// session gives the same output as a plain session, and it also checks every reuse.
    fn case(&self, name: &str, jobs: usize) -> Case {
        let mut case = Case::new(name, self.root.path());
        case.session = None;
        case.jobs = jobs;
        case.cache = Some(self.cache.path().join("graphs.sqlite"));
        case
    }
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn rich_targeted_edits_match_a_clean_index() {
    let Some(corpus) = rich_root() else { return };
    let scratch = Scratch::new(&corpus);
    let mut s = scratch.case("rich", 4);
    s.step("cold");
    let loop_py = s.read("rich/_loop.py");
    s.write("rich/_loop.py", &format!("# a comment\n{loop_py}"));
    let comment = s.step("comment-only edit in _loop.py");
    assert!(comment.reused * 10 > comment.refs * 9, "{comment:?}");
    s.write("rich/_loop.py", &loop_py);
    s.replace(
        "rich/_loop.py",
        "def loop_last(values: Iterable[T]) -> Iterable[tuple[bool, T]]:",
        "def loop_last(values: Iterable[T]) -> Iterable[tuple[bool, T]]:\n    _probe = 1",
    );
    s.step("new statement in loop_last");
    s.write("rich/_loop.py", &loop_py);
    s.replace(
        "rich/_loop.py",
        "def loop_last(values: Iterable[T])",
        "def loop_last(values: Iterable[T], extra: int = 0)",
    );
    s.step("loop_last gains a parameter");
    s.write("rich/_loop.py", &loop_py);
    s.replace("rich/_loop.py", "def loop_last(", "def loop_last_renamed(");
    s.step("rename loop_last: the importers miss");
    s.write("rich/_loop.py", &loop_py);
    s.write(
        "rich/cells.py",
        &format!(
            "{}\n\ndef brand_new():\n    return 1\n",
            s.read("rich/cells.py")
        ),
    );
    s.write("rich/_newmod.py", "def newfn():\n    return 1\n");
    s.step("add a function to cells.py and a new module");
    s.remove("rich/_loop.py");
    s.step("delete _loop.py");
    s.write("rich/_loop.py", &loop_py);
    let text_py = s.read("rich/text.py");
    s.write(
        "rich/text.py",
        &format!("{text_py}\n\ndef cell_len(x):\n    return 0\n"),
    );
    s.step("create _loop.py again, and text.py defines cell_len after it imports it");
    s.write("rich/text.py", &text_py);
    let panel = s.read("rich/panel.py");
    s.replace(
        "rich/panel.py",
        "from .cells import cell_len",
        "from ._absent import cell_len",
    );
    s.step("panel.py imports a missing module");
    s.write("rich/_absent.py", "def cell_len(x):\n    return 0\n");
    s.step("the missing module appears");
    s.remove("rich/_absent.py");
    s.write("rich/panel.py", &panel);
    s.step("revert");
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn py_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), root, found);
            } else if e.path().extension().is_some_and(|x| x == "py") {
                found.push(
                    e.path()
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found
}

/// The `def name(` lines of a source at any indent: line index, indent, name.
fn all_defs(text: &str) -> Vec<(usize, usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let trimmed = l.trim_start();
            let rest = trimmed.strip_prefix("def ")?;
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            (!name.is_empty()).then(|| (i, l.len() - trimmed.len(), name))
        })
        .collect()
}

fn word_replace(text: &str, from: &str, to: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let pat: Vec<char> = from.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i..].starts_with(&pat)
            && (i == 0 || !is_word(chars[i - 1]))
            && (i + pat.len() >= chars.len() || !is_word(chars[i + pat.len()]))
        {
            out.push_str(to);
            i += pat.len();
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Apply one random edit. Return its description, or `None` when the edit does not apply.
fn try_edit(
    s: &Case,
    rng: &mut Rng,
    originals: &BTreeMap<String, String>,
    n: usize,
) -> Option<String> {
    let files = py_files(&s.root);
    let file = files[rng.below(files.len())].clone();
    let text = s.read(&file);
    let lines: Vec<&str> = text.lines().collect();
    let defs = all_defs(&text);
    let join = |v: Vec<String>| v.join("\n") + "\n";
    match rng.below(10) {
        0 => {
            s.write(&file, &format!("# edit {n}\n{text}"));
            Some(format!("comment at the top of {file}"))
        }
        1 => {
            let (_, _, name) = defs.get(rng.below(defs.len().max(1)))?;
            s.write(&file, &word_replace(&text, name, &format!("{name}_r{n}")));
            Some(format!("rename {name} in {file}, same file only"))
        }
        2 => {
            let (at, indent, name) = defs.get(rng.below(defs.len().max(1)))?;
            let mut end = at + 1;
            while end < lines.len() {
                let l = lines[end];
                let ind = l.len() - l.trim_start().len();
                if !l.trim().is_empty() && ind <= *indent && !l.trim_start().starts_with(')') {
                    break;
                }
                end += 1;
            }
            let kept: Vec<String> = lines[..*at]
                .iter()
                .chain(&lines[end..])
                .map(|l| l.to_string())
                .collect();
            s.write(&file, &join(kept));
            Some(format!("delete def {name} in {file}"))
        }
        3 => {
            s.write(
                &file,
                &format!("{text}\n\ndef added_{n}():\n    return {n}\n"),
            );
            Some(format!("add def added_{n} at the end of {file}"))
        }
        4 => {
            let cands: Vec<_> = defs
                .iter()
                .filter(|(i, _, _)| lines[*i].ends_with(':'))
                .collect();
            let (at, indent, name) = cands.get(rng.below(cands.len().max(1)))?;
            let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            out.insert(at + 1, format!("{}    _probe{n} = 1", " ".repeat(*indent)));
            s.write(&file, &join(out));
            Some(format!("statement in the body of {name} in {file}"))
        }
        5 => {
            let cands: Vec<_> = defs
                .iter()
                .filter(|(i, _, _)| {
                    let l = lines[*i];
                    l.ends_with(':')
                        && !l.contains('*')
                        && l.matches('(').count() == 1
                        && l.contains(')')
                })
                .collect();
            let (at, _, name) = cands.get(rng.below(cands.len().max(1)))?;
            let l = lines[*at];
            let close = l.rfind(')')?;
            let head = &l[..close];
            let sep = if head.ends_with('(') { "" } else { ", " };
            let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            out[*at] = format!("{head}{sep}_x{n}=None{}", &l[close..]);
            s.write(&file, &join(out));
            Some(format!("signature of {name} in {file}"))
        }
        6 => {
            let imported: Vec<String> = lines
                .iter()
                .filter(|l| l.starts_with("from ") && l.contains(" import ") && !l.contains('('))
                .flat_map(|l| {
                    l.split(" import ")
                        .nth(1)
                        .unwrap()
                        .split(',')
                        .map(|x| x.trim().split(" as ").last().unwrap().to_string())
                        .collect::<Vec<_>>()
                })
                .filter(|x| !x.is_empty() && x.chars().all(|c| c.is_alphanumeric() || c == '_'))
                .collect();
            let name = imported.get(rng.below(imported.len().max(1)))?;
            s.write(
                &file,
                &format!("{text}\n\ndef {name}(*a):\n    return None\n"),
            );
            Some(format!("a def of {name} shadows the import in {file}"))
        }
        7 => {
            let imports: Vec<(usize, &str)> = lines
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    l.starts_with("from .") && l.contains(" import ") && !l.contains('(')
                })
                .map(|(i, l)| (i, *l))
                .collect();
            let (at, line) = imports.get(rng.below(imports.len().max(1)))?;
            let (_, names) = line.split_once(" import ")?;
            let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
            let others: Vec<&String> = files
                .iter()
                .filter(|f| {
                    f.rsplit_once('/').map_or("", |(d, _)| d) == dir && !f.ends_with("__init__.py")
                })
                .collect();
            let target = others[rng.below(others.len())];
            let module = target.trim_end_matches(".py").rsplit('/').next().unwrap();
            let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            out[*at] = format!("from .{module} import {names}");
            s.write(&file, &join(out));
            Some(format!("an import in {file} names module {module}"))
        }
        8 => {
            if files.len() < 60 || file.ends_with("__init__.py") {
                return None;
            }
            s.remove(&file);
            Some(format!("delete file {file}"))
        }
        _ => {
            let (name, original) = originals.iter().nth(rng.below(originals.len())).unwrap();
            let current = fs::read_to_string(s.root.join(name)).ok();
            if current.as_deref() == Some(original) {
                return None;
            }
            s.write(name, original);
            Some(format!("restore {name}"))
        }
    }
}

fn random_edit(s: &Case, rng: &mut Rng, originals: &BTreeMap<String, String>, n: usize) -> String {
    for _ in 0..50 {
        if let Some(label) = try_edit(s, rng, originals, n) {
            return label;
        }
    }
    "no edit applied".to_string()
}

fn random_edits(name: &str, corpus: &Path, seed: u64, steps: usize, jobs: usize) {
    let scratch = Scratch::new(corpus);
    let mut s = scratch.case(name, jobs);
    let originals: BTreeMap<String, String> = py_files(&s.root)
        .into_iter()
        .map(|f| {
            let text = s.read(&f);
            (f, text)
        })
        .collect();
    let mut rng = Rng(seed);
    s.step("cold");
    for n in 0..steps {
        let label = random_edit(&s, &mut rng, &originals, n);
        s.step(&label);
    }
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn rich_random_edits_match_a_clean_index() {
    let Some(corpus) = rich_root() else { return };
    random_edits("rich-random", &corpus, 0x9E3779B97F4A7C15 ^ 1, 6, 4);
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn mypy_random_edit_matches_a_clean_index() {
    let Some(corpus) = mypy_root() else { return };
    random_edits("mypy-random", &corpus, 3, 1, 4);
}
