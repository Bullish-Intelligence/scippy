//! The setting `code.ignore_files`: the ignore files hide source code from every pack, and
//! `metalayer check` sees an edit of them.
//!
//! Each project has a `HOME` of its own, so no test reads the ignore file of the developer.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use protobuf::Message;
use scip::types::Index;
use serde_json::Value;

const ON: &str = "[code]\nignore_files = true\n";

struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let project = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(project.root()).unwrap();
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The global ignore file of git for this project.
    fn global(&self) -> PathBuf {
        self.dir.path().join("home/.config/git/ignore")
    }

    fn run(&self, args: &[&str]) -> Output {
        crate::common::scippy()
            .env("HOME", self.dir.path().join("home"))
            .args(args)
            .output()
            .unwrap()
    }

    fn database(&self) -> String {
        let path = self.dir.path().join("layer.sqlite");
        path.to_str().unwrap().to_owned()
    }

    /// Index with a database, and give the report.
    fn index(&self) -> Value {
        let (root, scip) = (self.root(), self.dir.path().join("index.scip"));
        let database = self.database();
        let output = self.run(&[
            "index",
            "--json",
            "--metalayer",
            &database,
            "-o",
            scip.to_str().unwrap(),
            root.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["value"].clone()
    }

    /// The paths of the documents of the SCIP index.
    fn indexed(&self) -> Vec<String> {
        self.index();
        let bytes = fs::read(self.dir.path().join("index.scip")).unwrap();
        let index = Index::parse_from_bytes(&bytes).unwrap();
        let paths = index.documents.iter().map(|d| d.relative_path.clone());
        paths.collect()
    }

    /// The exit code of `metalayer check`, and what it lists as changed and as new.
    fn check(&self, args: &[&str]) -> (i32, Vec<String>, Vec<String>) {
        let database = self.database();
        let mut all = vec!["metalayer", "check", "--json", "--db", &database];
        all.extend(args);
        let output = self.run(&all);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        let list = |key: &str| {
            let list = value["value"][key].as_array();
            let list = list.unwrap_or_else(|| panic!("{value}"));
            list.iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect()
        };
        (output.status.code().unwrap(), list("changed"), list("new"))
    }

    fn assert_fresh(&self) {
        let fresh = (0, Vec::new(), Vec::new());
        assert_eq!(self.check(&[]), fresh);
        assert_eq!(self.check(&["--discover"]), fresh);
    }

    /// The check says that `path` changed, and the next run makes the index fresh again.
    fn assert_stale(&self, path: &str) {
        let (code, changed, _) = self.check(&[]);
        assert_eq!((code, changed), (3, vec![path.to_owned()]));
        self.index();
        self.assert_fresh();
    }
}

/// Code of each pack, with ignore files that name a part of it.
fn code() -> Project {
    Project::new(&[
        (
            ".gitignore",
            "out/\n*_gen.py\n*_gen.rs\n*_gen.go\n!keep_gen.py\n",
        ),
        ("app.py", "x = 1\n"),
        ("a_gen.py", "x = 1\n"),
        ("keep_gen.py", "x = 1\n"),
        ("lib.rs", "pub fn f() {}\n"),
        ("a_gen.rs", "pub fn g() {}\n"),
        ("m.go", "package m\n"),
        ("a_gen.go", "package m\n"),
        ("out/b.py", "x = 1\n"),
        ("out/deep/c.rs", "pub fn h() {}\n"),
        ("sub/.ignore", "d.py\n"),
        ("sub/d.py", "x = 1\n"),
        ("sub/e.py", "x = 1\n"),
    ])
}

#[test]
fn without_the_setting_ignore_files_hide_no_code() {
    let indexed = code().indexed();
    assert_eq!(indexed.len(), 11, "{indexed:?}");
}

#[test]
fn the_setting_lets_ignore_files_hide_the_code_of_every_pack() {
    let project = code();
    project.write("scippy.toml", ON);
    assert_eq!(
        project.indexed(),
        ["app.py", "keep_gen.py", "lib.rs", "m.go", "sub/e.py"]
    );
    let report = project.index();
    // `.gitignore`, `scippy.toml`, `sub/.ignore` and the five files: nothing of `out`.
    assert_eq!(report["files"]["discovered"], 8, "{report}");
    assert_eq!(report["files"]["discovery_skipped"], 0, "{report}");
}

/// A folder that is not walked is no lost input. An administrator reads it anyway, and the test
/// then only says that nothing in it is indexed.
#[cfg(unix)]
#[test]
fn an_ignored_folder_that_cannot_be_read_is_no_loss() {
    use std::os::unix::fs::PermissionsExt;

    let files = [
        (".gitignore", "locked/\n"),
        ("scippy.toml", ON),
        ("app.py", "x = 1\n"),
        ("locked/a.py", "x = 1\n"),
    ];
    let project = Project::new(&files);
    let locked = project.root().join("locked");
    let mode = |mode| fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    let indexed = project.indexed();
    mode(0o755);
    assert_eq!(indexed, ["app.py"]);
}

#[test]
fn a_link_to_ignored_code_is_unindexed_and_an_ignored_manifest_is_no_input() {
    let project = Project::new(&[
        (".gitignore", "gone/\n"),
        ("scippy.toml", ON),
        ("app.py", "x = 1\n"),
        ("Home.md", "[a](gone/tool.py)\n"),
        ("gone/tool.py", "x = 1\n"),
        ("gone/pyproject.toml", "[project]\nname = \"gone\"\n"),
    ]);
    project.index();
    let database = project.database();
    let output = project.run(&["metalayer", "edges", "--json", "--db", &database]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("\"state\":\"unindexed\""), "{text}");
    // The manifest is no input, so its edit leaves the index fresh.
    project.write("gone/pyproject.toml", "[project]\nname = \"other\"\n");
    project.assert_fresh();
}

#[test]
fn a_wrong_table_or_key_of_the_settings_fails_the_run() {
    for wrong in [
        "[code]\nignore_file = true\n",
        "[code]\nignore_files = \"yes\"\n",
        "[python]\nx = 1\n",
        "[unknown]\n",
        "code = 1\n",
        "code = []\n",
        "code = [true]\n",
        "[[code]]\n",
        "notes = 1\n",
    ] {
        let project = Project::new(&[("scippy.toml", wrong), ("app.py", "x = 1\n")]);
        let (root, scip) = (project.root(), project.dir.path().join("index.scip"));
        let output = project.run(&[
            "index",
            "-o",
            scip.to_str().unwrap(),
            root.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(1), "{wrong}: {output:?}");
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("scippy.toml"), "{wrong}: {message}");
        if wrong.contains("code = ") || wrong.contains("[[code]]") {
            assert!(
                message.contains("`code` must be a table"),
                "{wrong}: {message}"
            );
        }
    }
}

#[test]
fn check_sees_an_edit_a_removal_and_an_appearance_of_an_ignore_file() {
    let project = Project::new(&[
        ("scippy.toml", ON),
        ("app.py", "x = 1\n"),
        ("sub/.gitignore", "a.py\n"),
        ("sub/b.py", "x = 1\n"),
    ]);
    project.index();
    project.assert_fresh();
    assert_eq!(project.index()["metalayer"]["publish_skipped"], true);
    project.assert_fresh();

    for name in [".gitignore", ".ignore", ".lociignore", ".git/info/exclude"] {
        project.write(name, "x\n");
        project.assert_stale(name);
        project.write(name, "y\n");
        project.assert_stale(name);
        fs::remove_file(project.root().join(name)).unwrap();
        let (code, _, _) = project.check(&[]);
        assert_eq!(code, 3, "{name}");
        project.index();
        project.assert_fresh();
    }

    project.write("sub/.gitignore", "b.py\n");
    project.assert_stale("sub/.gitignore");

    // A plain check walks nothing, so only `--discover` sees a new file below the root.
    project.write("sub/.ignore", "c.py\n");
    assert_eq!(project.check(&[]).0, 0);
    let (code, changed, new) = project.check(&["--discover"]);
    assert_eq!(
        (code, changed, new),
        (3, vec![], vec!["sub/.ignore".to_owned()])
    );
}

#[test]
fn check_sees_the_global_ignore_file() {
    let project = Project::new(&[("scippy.toml", ON), ("app.py", "x = 1\n")]);
    project.index();
    project.assert_fresh();
    let global = project.global();
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(&global, "x\n").unwrap();
    project.assert_stale(global.to_str().unwrap());
    fs::write(&global, "app.py\n").unwrap();
    project.assert_stale(global.to_str().unwrap());
    assert_eq!(project.indexed(), Vec::<String>::new());

    // The path of the machine stays out of the files that are meant to be shared.
    let home = project.dir.path().join("home");
    let home = home.to_str().unwrap().as_bytes();
    let holds = |bytes: &[u8]| bytes.windows(home.len()).any(|w| w == home);
    let scip = fs::read(project.dir.path().join("index.scip")).unwrap();
    assert!(!holds(&scip));
    let database = project.database();
    let export = project.run(&["metalayer", "export", "--db", &database]);
    assert_eq!(export.status.code(), Some(0), "{export:?}");
    assert!(!holds(&export.stdout));
}

/// `check --discover` reads the same settings as the run: a table of a pack with no file in the
/// project is no error, and ignored code is not new.
#[test]
fn check_discover_reads_the_settings_of_the_run() {
    let settings = format!("{ON}[notes]\nid_keys = [\"id\"]\n");
    let project = Project::new(&[
        (".gitignore", "gone/\n"),
        ("scippy.toml", &settings),
        ("app.py", "x = 1\n"),
        ("gone/a.py", "x = 1\n"),
    ]);
    project.index();
    project.assert_fresh();
}

/// What is no regular file, such as the null device, holds no patterns that `check` can compare.
#[cfg(unix)]
#[test]
fn the_null_device_as_the_global_ignore_file_leaves_the_index_fresh() {
    let project = Project::new(&[("app.py", "x = 1\n")]);
    let config = project.dir.path().join("home/.gitconfig");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(config, "[core]\n\texcludesFile = /dev/null\n").unwrap();
    project.index();
    project.assert_fresh();
}

#[cfg(unix)]
#[test]
fn an_ignore_file_that_links_to_the_null_device_leaves_the_index_fresh() {
    let project = Project::new(&[("app.py", "x = 1\n"), ("sub/b.py", "x = 1\n")]);
    for name in [".gitignore", "sub/.gitignore"] {
        std::os::unix::fs::symlink("/dev/null", project.root().join(name)).unwrap();
    }
    project.index();
    project.assert_fresh();
}
