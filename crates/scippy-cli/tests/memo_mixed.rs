//! A `Session` keeps one memo for each pack. A run with Python and TypeScript in one project
//! reuses the results of both packs, and a change of a TypeScript support file drops only the
//! memo of the TypeScript pack.

use std::fs;
use std::path::Path;

use scippy_core::{
    AnalysisResult, IndexRequest, LanguagePack, PreparedWorkspace, Session, ShardRun, analyze,
};
use scippy_python::PythonPack;
use scippy_typescript::TypeScriptPack;

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "moduleResolution": "Bundler",
    "baseUrl": "src",
    "paths": { "@lib/*": ["lib/*"] }
  },
  "include": ["src"]
}
"#;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn replace(root: &Path, rel: &str, from: &str, to: &str) {
    let text = fs::read_to_string(root.join(rel)).unwrap();
    assert!(text.contains(from), "{rel} lacks {from:?}");
    write(root, rel, &text.replacen(from, to, 1));
}

fn fixture(root: &Path) {
    write(
        root,
        "package.json",
        r#"{ "name": "@acme/app", "version": "1.2.3" }"#,
    );
    write(root, "tsconfig.json", TSCONFIG);
    write(
        root,
        "src/lib/f.ts",
        "export function feather(a: number) { return a; }\n",
    );
    write(root, "src/lib/g.ts", "export const gadget = 1;\n");
    write(
        root,
        "src/app/main.ts",
        "import { feather } from \"@lib/f\";\nimport { gadget } from \"@lib/g\";\nexport const all = [feather(1), gadget];\n",
    );
    write(root, "py/util.py", "def helper(x):\n    return x + 1\n");
    write(
        root,
        "py/app.py",
        "from util import helper\n\n\ndef main():\n    return helper(2)\n",
    );
}

struct Run {
    snapshot: AnalysisResult,
    shards: Vec<ShardRun>,
}

fn clean(root: &Path, packs: &[&dyn LanguagePack]) -> AnalysisResult {
    let request = IndexRequest::new(root, "");
    let workspace = PreparedWorkspace::new(&request, packs).unwrap();
    analyze(&workspace, None).unwrap()
}

fn with(session: &mut Session, root: &Path, packs: &[&dyn LanguagePack]) -> Run {
    let request = IndexRequest::new(root, "");
    let workspace = PreparedWorkspace::new(&request, packs).unwrap();
    let snapshot = session.analyze(&workspace).unwrap();
    Run {
        snapshot,
        shards: session.take_runs(),
    }
}

impl Run {
    fn pack(&self, id: &str) -> &ShardRun {
        let found: Vec<&ShardRun> = self.shards.iter().filter(|r| r.pack == id).collect();
        assert_eq!(found.len(), 1, "one shard run of {id}: {:?}", self.shards);
        found[0]
    }
}

#[test]
fn python_and_typescript_keep_separate_memos() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let packs: [&dyn LanguagePack; 2] = [&PythonPack, &TypeScriptPack];
    let mut session = Session::new();
    let mut audit = Session::audited();
    let mut step = |label: &str| {
        let expect = clean(root, &packs);
        let run = with(&mut session, root, &packs);
        let audited = with(&mut audit, root, &packs);
        assert!(
            expect == run.snapshot,
            "{label}: the session differs from a clean index"
        );
        assert!(expect == audited.snapshot, "{label}: the audit differs");
        for r in &audited.shards {
            assert_eq!(r.audit_unsound, 0, "{label}: a wrong reuse in {r:?}");
        }
        run
    };
    let cold = step("cold");
    for id in ["python", "typescript"] {
        assert!(
            cold.pack(id).cold && cold.pack(id).refs_total > 0,
            "{:?}",
            cold.shards
        );
    }
    // Both packs use the unnamed shard. Each keeps its own memo.
    let noop = step("no change");
    for id in ["python", "typescript"] {
        let r = noop.pack(id);
        assert_eq!(
            (r.reused, r.fallback.as_deref()),
            (r.refs_total, None),
            "{id}: {r:?}"
        );
    }
    replace(root, "py/util.py", "return x + 1", "return x + 2");
    let py_edit = step("Python body edit");
    assert_eq!(
        py_edit.pack("typescript").reused,
        py_edit.pack("typescript").refs_total
    );
    assert!(py_edit.pack("python").reused > 0, "{:?}", py_edit.shards);
    replace(
        root,
        "src/lib/g.ts",
        "export const gadget = 1;",
        "// note\nexport const gadget = 1;",
    );
    let ts_edit = step("TypeScript comment edit");
    assert_eq!(
        ts_edit.pack("python").reused,
        ts_edit.pack("python").refs_total
    );
    assert!(
        ts_edit.pack("typescript").reused > 0,
        "{:?}",
        ts_edit.shards
    );
}

#[test]
fn a_change_of_a_support_file_drops_only_its_pack() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let packs: [&dyn LanguagePack; 2] = [&PythonPack, &TypeScriptPack];
    let mut session = Session::new();
    let mut audit = Session::audited();
    let mut step = |label: &str| {
        let expect = clean(root, &packs);
        let run = with(&mut session, root, &packs);
        let audited = with(&mut audit, root, &packs);
        assert!(
            expect == run.snapshot,
            "{label}: the session differs from a clean index"
        );
        assert!(expect == audited.snapshot, "{label}: the audit differs");
        for r in &audited.shards {
            assert_eq!(r.audit_unsound, 0, "{label}: a wrong reuse in {r:?}");
        }
        run
    };
    step("cold");
    // The path mapping decides where `@lib/f` goes. A change must not keep old results.
    replace(
        root,
        "tsconfig.json",
        "\"@lib/*\": [\"lib/*\"]",
        "\"@lib/*\": [\"nowhere/*\"]",
    );
    let moved = step("the path mapping points elsewhere");
    let ts = moved.pack("typescript");
    assert!(ts.fallback.is_some() && ts.reused == 0, "{ts:?}");
    let py = moved.pack("python");
    assert_eq!(
        (py.reused, py.fallback.as_deref()),
        (py.refs_total, None),
        "{py:?}"
    );
    replace(
        root,
        "tsconfig.json",
        "\"@lib/*\": [\"nowhere/*\"]",
        "\"@lib/*\": [\"lib/*\"]",
    );
    let back = step("the path mapping returns");
    assert!(
        back.pack("typescript").fallback.is_some(),
        "{:?}",
        back.shards
    );
    // The package name is in `package.json`, another support file.
    replace(root, "package.json", "@acme/app", "@acme/other");
    let renamed = step("package name changes");
    assert!(
        renamed.pack("typescript").fallback.is_some(),
        "{:?}",
        renamed.shards
    );
    // A new source file changes the file list that a support file reads.
    write(root, "src/lib/h.ts", "export const extra = 2;\n");
    let listed = step("a source file appears");
    assert!(
        listed.pack("typescript").fallback.is_some(),
        "{:?}",
        listed.shards
    );
    let again = step("no change");
    let ts = again.pack("typescript");
    assert_eq!(ts.reused, ts.refs_total, "{ts:?}");
}
