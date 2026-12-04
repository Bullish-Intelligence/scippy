//! Root reuse covers TypeScript roots. A run that takes the saved output of an unchanged
//! TypeScript root gives the same SCIP bytes and the same facts as a clean run.
//!
//! The vault has two TypeScript roots, `t1` and `t2`. One file of `t1` imports a file of `t2`
//! by a relative path. The TypeScript model has no dependency edge, so the import stays
//! unresolved and each root is a shard of its own. The project root holds `tsconfig.json`,
//! `package.json`, and one TypeScript file outside every root.

use std::fs;
use std::path::{Path, PathBuf};

use scippy_core::{AnalysisResult, IndexReport, IndexRequest, PreparedWorkspace, analyze};
use scippy_loci::LociPack;
use scippy_typescript::TypeScriptPack;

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

fn vault_toml(base: &Path, names: &[&str]) -> String {
    let mut text = String::from("schema = 1\nid = \"01a08b81-648f-70e8-bb5f-cd8c53f0f3b1\"\n\n");
    for name in names {
        text += &format!(
            "[[root]]\nname = \"{name}\"\npath = \"{}\"\nlister = \"walk\"\n\n",
            base.join("roots").join(name).display()
        );
    }
    text
}

const TSCONFIG: &str = r#"{ "compilerOptions": { "moduleResolution": "Bundler" } }"#;

fn vault() -> Vault {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let vault = base.join("vault");
    fs::create_dir_all(base.join("state")).unwrap();
    write(
        &vault,
        ".loci/vault.toml",
        &vault_toml(&base, &["t1", "t2"]),
    );
    write(&vault, "Home.md", "# Home\n\n[[t1/Guide]]\n");
    write(
        &vault,
        "package.json",
        r#"{ "name": "top", "version": "1.0.0" }"#,
    );
    write(&vault, "tsconfig.json", TSCONFIG);
    write(&vault, "top.ts", "export function top() { return 0; }\n");
    let roots = base.join("roots");
    write(&roots, "t1/Guide.md", "# Guide\n");
    write(
        &roots,
        "t1/src/main.ts",
        "import { util } from \"./util\";\nimport { far } from \"../../t2/src/lib\";\nexport const all = [util(), far()];\n",
    );
    write(
        &roots,
        "t1/src/util.ts",
        "export function util() { return 1; }\n",
    );
    write(
        &roots,
        "t2/src/lib.ts",
        "export function far() { return 2; }\nexport class Box { open() { return far(); } }\n",
    );
    write(
        &roots,
        "t2/src/use.ts",
        "import { Box } from \"./lib\";\nnew Box().open();\n",
    );
    Vault {
        cache: base.join("state/graphs.sqlite"),
        _scratch: scratch,
        base,
        vault,
    }
}

struct Run {
    indexed: Vec<String>,
    snapshot: AnalysisResult,
    bytes: Vec<u8>,
    report: IndexReport,
}

impl Vault {
    fn root(&self, name: &str) -> PathBuf {
        self.base.join("roots").join(name)
    }

    fn run(&self, name: &str, configure: impl FnOnce(&mut IndexRequest)) -> Run {
        let output = self.base.join(format!("state/{name}.scip"));
        let mut request = IndexRequest::new(&self.vault, &output);
        request.jobs = 4;
        configure(&mut request);
        let snapshot = PreparedWorkspace::new(&request, &[&TypeScriptPack, &LociPack])
            .and_then(|workspace| analyze(&workspace, None))
            .unwrap();
        let report = snapshot.report().clone();
        let bytes = snapshot.encode_scip().unwrap();
        let mut indexed: Vec<String> = report
            .root_reuse
            .iter()
            .filter(|r| !r.reused)
            .map(|r| r.shard.clone())
            .collect();
        indexed.sort();
        Run {
            indexed,
            snapshot,
            bytes,
            report,
        }
    }

    /// Index with reuse and the cache, then with no reuse. The two must agree. Return the
    /// shards that the first run indexed.
    fn check(&self, step: &str) -> Vec<String> {
        let reused = self.run(step, |r| r.graph_cache = Some(self.cache.clone()));
        assert!(reused.report.root_reuse_enabled);
        let clean = self.run(&format!("{step}-clean"), |_| {});
        assert!(!clean.report.root_reuse_enabled);
        assert!(reused.bytes == clean.bytes, "SCIP bytes differ at {step}");
        assert_eq!(reused.snapshot, clean.snapshot, "facts differ at {step}");
        reused.indexed
    }
}

const ALL: [&str; 3] = [".", "t1", "t2"];

fn unchanged() -> Vec<String> {
    Vec::new()
}

#[test]
fn a_typescript_root_hits_when_unchanged_and_misses_when_a_file_changes() {
    let v = vault();
    assert_eq!(v.check("cold"), ALL);
    assert_eq!(v.check("same"), unchanged());

    // An edit of a file misses its root only.
    write(
        &v.root("t1"),
        "src/util.ts",
        "export function util() { return 2; }\n",
    );
    assert_eq!(v.check("edit"), ["t1"]);
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn a_typescript_root_misses_for_a_rename_an_added_file_a_dialect_and_a_top_file() {
    let v = vault();
    assert_eq!(v.check("cold"), ALL);

    // A rename of an export misses its root, and the importing file in the same root changes
    // its binding.
    write(
        &v.root("t1"),
        "src/util.ts",
        "export function util2() { return 2; }\n",
    );
    assert_eq!(v.check("rename"), ["t1"]);
    write(
        &v.root("t1"),
        "src/util.ts",
        "export function util() { return 2; }\n",
    );
    assert_eq!(v.check("rename-back"), ["t1"]);

    // A file added, then deleted. A new file can win an import in the same root.
    write(&v.root("t2"), "src/more.ts", "export const more = 3;\n");
    assert_eq!(v.check("added"), ["t2"]);
    fs::remove_file(v.root("t2").join("src/more.ts")).unwrap();
    assert_eq!(v.check("deleted"), ["t2"]);

    // A file with another dialect (`.tsx`) and a declaration file.
    write(
        &v.root("t2"),
        "src/view.tsx",
        "export const View = () => <div />;\n",
    );
    assert_eq!(v.check("tsx"), ["t2"]);
    write(
        &v.root("t2"),
        "src/types.d.ts",
        "export type Id = number;\n",
    );
    assert_eq!(v.check("dts"), ["t2"]);

    // A file outside every root.
    write(&v.vault, "top.ts", "export function top() { return 1; }\n");
    assert_eq!(v.check("top"), ["."]);
}

#[test]
fn a_change_in_a_root_that_a_file_imports_by_path_keeps_the_output_equal_to_a_clean_run() {
    let v = vault();
    assert_eq!(v.check("cold"), ALL);

    // `t1` imports `far` from `t2` by a relative path. The model gives no edge, so `t1` loads
    // nothing from `t2`, and an edit of `t2` leaves `t1` saved. The output must still equal a
    // clean run: `check` compares it.
    write(
        &v.root("t2"),
        "src/lib.ts",
        "export function far() { return 3; }\nexport class Box { open() { return far(); } }\n",
    );
    assert_eq!(v.check("far-edit"), ["t2"]);

    // The export that `t1` imports goes away.
    write(&v.root("t2"), "src/lib.ts", "export class Box {}\n");
    assert_eq!(v.check("far-removed"), ["t2"]);
}

#[test]
#[ignore = "slow: runs in opt:slow"]
fn a_support_file_change_misses_the_roots_and_equals_a_clean_run() {
    let v = vault();
    assert_eq!(v.check("cold"), ALL);

    // `tsconfig.json` and `package.json` of the project root feed the support files and the
    // input hash of the pack.
    write(
        &v.vault,
        "tsconfig.json",
        r#"{ "compilerOptions": { "moduleResolution": "Bundler", "baseUrl": "." } }"#,
    );
    let indexed = v.check("tsconfig");
    assert!(indexed.contains(&".".to_owned()), "{indexed:?}");

    write(
        &v.vault,
        "package.json",
        r#"{ "name": "top", "version": "2.0.0" }"#,
    );
    let indexed = v.check("package");
    assert!(indexed.contains(&".".to_owned()), "{indexed:?}");

    // A changed file inside a root while the support files stay: the same root only.
    assert_eq!(v.check("same"), unchanged());
}
