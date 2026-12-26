//! Golden cases for `scippy metalayer export`.
//!
//! The fixture is `tests/fixtures/export/`: a Python package (`pkg/sample.py` is the probe of the
//! second review of project 050) and a note. The test indexes a copy of it once per process.
//! Each test checks the contract with assertions. `golden` checks the whole envelope too.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;

use crate::common::copy_tree;
use crate::query_golden::harness::{golden_db, run, scratch_db};

struct Indexed {
    db: PathBuf,
    root: PathBuf,
}

fn indexed() -> &'static Indexed {
    static INDEXED: OnceLock<Indexed> = OnceLock::new();
    INDEXED.get_or_init(|| {
        let db = scratch_db("export");
        let dir = db.with_file_name("export-project");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_file(&db);
        let root = dir.join("project");
        copy_tree(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/export"),
            &root,
        );
        let out = crate::common::scippy()
            .arg("index")
            .arg(&root)
            .arg("--output")
            .arg(dir.join("index.scip"))
            .arg("--metalayer")
            .arg(&db)
            .output()
            .unwrap();
        assert!(
            crate::common::finished(&out),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Indexed { db, root }
    })
}

/// The export value of the fixture, and the text of the stdout.
fn export() -> (Value, String) {
    let db = &indexed().db;
    let out = run(&["export", "--db", db.to_str().unwrap(), "--json"]);
    assert_eq!(
        out.status, 0,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let envelope: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "export");
    (envelope["value"].clone(), out.stdout)
}

fn source(path: &str) -> String {
    fs::read_to_string(indexed().root.join(path)).unwrap()
}

fn span(value: &Value) -> (usize, usize) {
    let a = value.as_array().expect("a span");
    (
        a[0].as_u64().unwrap() as usize,
        a[1].as_u64().unwrap() as usize,
    )
}

/// The sites of a file.
fn sites_of(value: &Value, file: &str) -> Vec<Value> {
    value["sites"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["file"] == file)
        .cloned()
        .collect()
}

/// The sites of a file that have this name, as `(kind, site)`.
fn named(value: &Value, file: &str, name: &str) -> Vec<Value> {
    sites_of(value, file)
        .into_iter()
        .filter(|s| s["name"] == name)
        .collect()
}

fn by_id<'a>(value: &'a Value, id: &Value) -> &'a Value {
    value["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| &s["id"] == id)
        .expect("a site with this id")
}

/// The text of a span of a file.
fn text(file: &str, range: &Value) -> String {
    let (start, end) = span(range);
    String::from_utf8(source(file).as_bytes()[start..end].to_vec()).unwrap()
}

const SAMPLE: &str = "pkg/sample.py";
const EXTRAS: &str = "pkg/extras.py";
const NOTE: &str = "notes/note.md";

#[test]
fn default() {
    golden_db("default", &indexed().db, &["export"], 0);
}

#[test]
fn two_runs_give_identical_bytes() {
    let (_, first) = export();
    let (_, second) = export();
    assert_eq!(first, second);
}

#[test]
fn each_site_has_a_unique_id_and_lies_inside_its_container() {
    let (value, _) = export();
    let sites = value["sites"].as_array().unwrap();
    let mut ids: Vec<u64> = sites.iter().map(|s| s["id"].as_u64().unwrap()).collect();
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), count);
    for site in sites {
        let (start, end) = span(&site["extent"]);
        match site["container"].as_u64() {
            None => assert_eq!(site["kind"], "module", "{site}"),
            Some(_) => {
                let outer = by_id(&value, &site["container"]);
                let (o_start, o_end) = span(&outer["extent"]);
                assert_eq!(outer["file"], site["file"]);
                assert!(o_start <= start && end <= o_end, "{site} in {outer}");
            }
        }
        if !site["body"].is_null() {
            let (b_start, b_end) = span(&site["body"]);
            assert!(start <= b_start && b_end <= end, "{site}");
        }
    }
}

#[test]
fn module_spans_the_file_and_has_no_container() {
    let (value, _) = export();
    for file in [SAMPLE, EXTRAS, NOTE] {
        let modules: Vec<Value> = sites_of(&value, file)
            .into_iter()
            .filter(|s| s["kind"] == "module")
            .collect();
        assert_eq!(modules.len(), 1, "{file}");
        assert_eq!(
            span(&modules[0]["extent"]),
            (0, source(file).len()),
            "{file}"
        );
        assert!(modules[0]["container"].is_null(), "{file}");
        assert!(modules[0]["body"].is_null(), "{file}");
    }
}

#[test]
fn decorated_function_and_class_start_at_the_first_decorator() {
    let (value, _) = export();
    // The property getter and the setter of the probe.
    let getter = named(&value, SAMPLE, "value")
        .into_iter()
        .filter(|s| s["kind"] == "function")
        .collect::<Vec<_>>();
    assert_eq!(getter.len(), 2);
    assert!(text(SAMPLE, &getter[0]["extent"]).starts_with("@property\n    def value(self):"));
    assert!(
        text(SAMPLE, &getter[1]["extent"])
            .starts_with("@value.setter\n    def value(self, value):")
    );
    // A decorated class.
    let point = &named(&value, EXTRAS, "Point")[0];
    assert_eq!(point["kind"], "class");
    assert!(
        text(EXTRAS, &point["extent"])
            .starts_with("@dataclasses.dataclass(frozen=True)\nclass Point:")
    );
    // An undecorated definition starts at `def`.
    let greet = &named(&value, EXTRAS, "greet")[0];
    assert!(text(EXTRAS, &greet["extent"]).starts_with("def greet("));
}

#[test]
fn the_docstring_is_inside_the_body() {
    let (value, _) = export();
    let greet = &named(&value, EXTRAS, "greet")[0];
    assert!(text(EXTRAS, &greet["body"]).starts_with("\"\"\"Say hello.\"\"\""));
    let point = &named(&value, EXTRAS, "Point")[0];
    assert!(text(EXTRAS, &point["body"]).starts_with("\"\"\"A point.\"\"\""));
}

#[test]
fn a_method_is_a_function_site_inside_its_class() {
    let (value, _) = export();
    let norm = &named(&value, EXTRAS, "norm")[0];
    assert_eq!(norm["kind"], "function");
    assert_eq!(norm["symbol_kind"], "Method");
    let class = by_id(&value, &norm["container"]);
    assert_eq!(class["name"], "Point");
    assert_eq!(class["kind"], "class");
    // The body is the block of the method.
    assert!(text(EXTRAS, &norm["body"]).starts_with("\"\"\"The size of the point.\"\"\""));
    assert!(text(EXTRAS, &norm["body"]).ends_with("* scale"));
}

#[test]
fn a_field_set_in_two_methods_has_two_sites_that_are_not_functions() {
    let (value, _) = export();
    let labels = named(&value, SAMPLE, "label");
    assert_eq!(labels.len(), 2, "{labels:?}");
    assert_eq!(labels[0]["symbol"], labels[1]["symbol"]);
    let mut methods = Vec::new();
    for site in &labels {
        assert_ne!(site["kind"], "function");
        assert_eq!(site["kind"], "field");
        let container = by_id(&value, &site["container"]);
        assert_eq!(container["kind"], "function");
        methods.push(container["name"].as_str().unwrap().to_owned());
    }
    methods.sort();
    assert_eq!(methods, ["__init__", "reset"]);
}

#[test]
fn a_field_and_a_property_share_one_symbol_with_three_sites() {
    let (value, _) = export();
    let values = named(&value, SAMPLE, "value");
    // Three sites of `Box.value`: the assignment, the getter, and the setter. The setter also
    // has a parameter named `value`. It is another symbol.
    let own: Vec<&Value> = values.iter().filter(|s| s["kind"] != "parameter").collect();
    assert_eq!(own.len(), 3, "{own:?}");
    assert!(own.iter().all(|s| s["symbol"] == own[0]["symbol"]));
    let kinds: Vec<&str> = own.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds.iter().filter(|k| **k == "function").count(),
        2,
        "{kinds:?}"
    );
    // The assignment site is a field, not a function.
    let assignment: Vec<&&Value> = own.iter().filter(|s| s["kind"] != "function").collect();
    assert_eq!(assignment.len(), 1);
    assert_eq!(assignment[0]["kind"], "field");
    for site in &own {
        let container = by_id(&value, &site["container"]);
        if site["kind"] == "function" {
            assert_eq!(container["name"], "Box");
            assert_eq!(container["kind"], "class");
        } else {
            assert_eq!(container["name"], "__init__");
        }
    }
}

#[test]
fn a_rebinding_assignment_is_a_site_of_the_function_symbol_and_not_a_function() {
    let (value, _) = export();
    let wrapper = named(&value, SAMPLE, "wrapper");
    assert_eq!(wrapper.len(), 2, "{wrapper:?}");
    assert_eq!(wrapper[0]["symbol"], wrapper[1]["symbol"]);
    let kinds: Vec<&str> = wrapper
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["function", "variable"]);
    let assignment = &wrapper[1];
    assert_eq!(text(SAMPLE, &assignment["extent"]), "wrapper");
    assert!(assignment["body"].is_null());
    assert_eq!(by_id(&value, &assignment["container"])["kind"], "module");
}

#[test]
fn a_nested_function_has_no_site() {
    let (value, _) = export();
    assert!(named(&value, SAMPLE, "inner").is_empty());
    assert_eq!(named(&value, SAMPLE, "outer").len(), 1);
}

#[test]
fn a_parameter_is_inside_its_function() {
    let (value, _) = export();
    let name = &named(&value, EXTRAS, "name")[0];
    assert_eq!(name["kind"], "parameter");
    let function = by_id(&value, &name["container"]);
    assert_eq!(function["name"], "greet");
    assert_eq!(function["kind"], "function");
    let scale = &named(&value, EXTRAS, "scale")[0];
    assert_eq!(by_id(&value, &scale["container"])["name"], "norm");
}

#[test]
fn offsets_are_utf8_bytes_after_non_ascii_text() {
    let (value, _) = export();
    let text_of_file = source(EXTRAS);
    assert_ne!(text_of_file.len(), text_of_file.chars().count());
    let greet = &named(&value, EXTRAS, "greet")[0];
    let (start, _) = span(&greet["extent"]);
    assert_eq!(
        start,
        text_of_file.find("def greet(").unwrap(),
        "the byte offset of the function"
    );
    // The file size in the manifest counts bytes too.
    let file = value["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == EXTRAS)
        .unwrap();
    assert_eq!(file["size"].as_u64().unwrap() as usize, text_of_file.len());
}

#[test]
fn sections_end_at_the_next_heading_of_the_same_or_a_higher_level() {
    let (value, _) = export();
    let note = source(NOTE);
    let section = |name: &str| named(&value, NOTE, name).remove(0);
    let ranges = |s: &Value| {
        let (start, end) = span(&s["extent"]);
        note[start..end].to_owned()
    };
    // A level-1 section holds its sub-sections and ends at the next level-1 heading.
    let first = section("Überblick");
    assert_eq!(first["kind"], "section");
    assert!(ranges(&first).starts_with("# Überblick\n"));
    assert!(ranges(&first).contains("### Deep"));
    assert!(ranges(&first).ends_with("Second text.\n\n"));
    // A level-2 section ends at the next level-2 heading, and holds the level-3 section.
    let details = section("Details");
    assert!(ranges(&details).starts_with("## Details\n"));
    assert!(ranges(&details).contains("### Deep"));
    assert!(ranges(&details).ends_with("Deep text. ^deep-block\n\n"));
    // The last section ends at the end of the file.
    let closing = section("Closing");
    assert_eq!(span(&closing["extent"]).1, note.len());
    // The body starts after the text of the heading.
    let (start, end) = span(&first["body"]);
    assert!(note[start..end].starts_with("\n\nThe first section."));
    assert_eq!(end, span(&first["extent"]).1);
    // The container of a section is its parent section, or the note.
    assert_eq!(by_id(&value, &details["container"])["name"], "Überblick");
    assert_eq!(
        by_id(&value, &section("Deep")["container"])["name"],
        "Details"
    );
    assert_eq!(by_id(&value, &first["container"])["kind"], "module");
    assert_eq!(by_id(&value, &closing["container"])["kind"], "module");
}

#[test]
fn a_block_has_its_anchor_span_and_lies_inside_its_section() {
    let (value, _) = export();
    let blocks: Vec<Value> = sites_of(&value, NOTE)
        .into_iter()
        .filter(|s| s["kind"] == "anchor")
        .collect();
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    let deep = blocks
        .iter()
        .find(|b| b["name"] == "block:deep-block")
        .unwrap();
    assert_eq!(text(NOTE, &deep["extent"]), "^deep-block");
    assert!(deep["body"].is_null());
    assert_eq!(by_id(&value, &deep["container"])["name"], "Deep");
    let intro = blocks.iter().find(|b| b["name"] == "block:intro").unwrap();
    assert_eq!(by_id(&value, &intro["container"])["name"], "Überblick");
}

#[test]
fn files_name_their_root() {
    let (value, _) = export();
    for file in value["files"].as_array().unwrap() {
        // The fixture has no extra root, so every file belongs to the project root.
        assert_eq!(file["root"], "", "{file}");
    }
}

#[test]
fn the_export_reads_no_source_text() {
    let (_, stdout) = export();
    assert!(
        !stdout.contains("Say hello."),
        "the export holds source text"
    );
    assert!(
        !stdout.contains("The first section."),
        "the export holds source text"
    );
}

#[test]
fn the_export_has_no_limit_option() {
    let db = indexed().db.clone();
    let out = run(&[
        "export",
        "--db",
        db.to_str().unwrap(),
        "--json",
        "--limit",
        "1",
    ]);
    assert_eq!(out.status, 2);
}

/// The sites of one file as the database stores them, with the name of each site.
struct Sites<'a> {
    names: &'a [String],
    sites: Vec<Value>,
}

impl Sites<'_> {
    fn name(&self, at: usize) -> &str {
        &self.names[self.sites[at]["entity"].as_u64().unwrap() as usize]
    }

    fn at(&self, name: &str) -> Option<usize> {
        (0..self.sites.len()).find(|&at| self.name(at) == name)
    }

    fn of_kind(&mut self, kind: &str) -> impl Iterator<Item = &mut Value> {
        self.sites.iter_mut().filter(move |s| s["kind"] == kind)
    }
}

/// A copy of the fixture database where `change` edits the stored sites of each file. Return the
/// envelope and the exit code.
fn corrupted(name: &str, mut change: impl FnMut(&mut Sites)) -> (i32, Value) {
    let copy = scratch_db(&format!("export-{name}"));
    let _ = fs::remove_file(&copy);
    fs::copy(&indexed().db, &copy).unwrap();
    let wal = indexed().db.with_extension("sqlite-wal");
    if wal.exists() {
        fs::copy(&wal, copy.with_extension("sqlite-wal")).unwrap();
    }
    let conn = rusqlite::Connection::open(&copy).unwrap();
    let column = |sql: &str| -> Vec<String> {
        let mut statement = conn.prepare(sql).unwrap();
        let rows = statement.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let names: Vec<String> = column("SELECT value FROM entity ORDER BY ix")
        .iter()
        .map(|text| {
            let entity: Value = serde_json::from_str(text).unwrap();
            entity["name"].as_str().unwrap().to_owned()
        })
        .collect();
    let mut changed = 0;
    for (ix, text) in column("SELECT facts FROM file ORDER BY ix")
        .iter()
        .enumerate()
    {
        // The column holds the references and the sites of the file.
        let (references, sites): (Value, Vec<Value>) = serde_json::from_str(text).unwrap();
        let mut file = Sites {
            names: &names,
            sites: sites.clone(),
        };
        change(&mut file);
        if file.sites != sites {
            let text = serde_json::to_string(&(references, file.sites)).unwrap();
            conn.execute(
                "UPDATE file SET facts = ?1 WHERE ix = ?2",
                rusqlite::params![text, ix as i64],
            )
            .unwrap();
            changed += 1;
        }
    }
    assert!(changed > 0, "{name}: the change touched no file");
    drop(conn);
    let out = run(&["export", "--db", copy.to_str().unwrap(), "--json"]);
    (out.status, serde_json::from_str(&out.stdout).unwrap())
}

fn assert_refused(name: &str, change: impl FnMut(&mut Sites), kind: &str) {
    let (status, envelope) = corrupted(name, change);
    assert_eq!(status, 1, "{envelope}");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["kind"], kind, "{envelope}");
    crate::query_golden::harness::validate(&envelope).unwrap();
}

#[test]
fn an_extent_outside_its_file_is_refused() {
    assert_refused(
        "extent",
        |file| {
            for site in file.of_kind("class") {
                site["extent"]["end"] = (site["extent"]["end"].as_u64().unwrap() + 100000).into();
            }
        },
        "export-extent",
    );
}

#[test]
fn a_body_outside_its_extent_is_refused() {
    assert_refused(
        "body",
        |file| {
            for site in file.of_kind("class") {
                site["body"] = serde_json::json!({"start": 0, "end": 1});
            }
        },
        "export-extent",
    );
}

#[test]
fn a_container_that_does_not_hold_its_site_is_refused() {
    assert_refused(
        "container",
        |file| {
            if let (Some(norm), Some(greet)) = (file.at("norm"), file.at("greet")) {
                file.sites[norm]["container"] = greet.into();
            }
        },
        "export-container",
    );
}

#[test]
fn an_indexed_file_without_a_module_site_is_accepted() {
    // Before project 004, step C, this change gave the error kind `export-module`.
    let (status, envelope) = corrupted("no-module", |file| {
        let module = file.sites.iter().position(|s| {
            s["kind"] == "module" && s["extent"] == serde_json::json!({"start": 0, "end": 409})
        });
        let Some(module) = module else { return };
        file.sites.remove(module);
        // A container is an index into the sites of the file.
        for site in &mut file.sites {
            match site["container"].as_u64().map(|c| c as usize) {
                Some(c) if c == module => {
                    site.as_object_mut().unwrap().remove("container");
                }
                Some(c) if c > module => site["container"] = (c - 1).into(),
                _ => {}
            }
        }
    });
    assert_eq!(status, 0, "{envelope}");
    assert_eq!(envelope["ok"], true);
    crate::query_golden::harness::validate(&envelope).unwrap();
    let sites = envelope["value"]["sites"].as_array().unwrap();
    assert!(
        sites
            .iter()
            .any(|s| s["container"].is_null() && s["kind"] != "module")
    );
}

#[test]
fn a_site_of_any_kind_may_have_no_container() {
    let (status, envelope) = corrupted("no-container", |file| {
        for site in &mut file.sites {
            site.as_object_mut().unwrap().remove("container");
        }
    });
    assert_eq!(status, 0, "{envelope}");
    assert!(
        envelope["value"]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["container"].is_null())
    );
}

#[test]
fn two_module_sites_in_one_file_are_refused() {
    assert_refused(
        "two-modules",
        |file| {
            if let Some(greet) = file.at("greet") {
                file.sites[greet]["kind"] = "module".into();
            }
        },
        "export-module",
    );
}
