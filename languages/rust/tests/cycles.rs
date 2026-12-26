//! Modules that import from each other: the answers do not depend on the order of the questions, and
//! the time does not explode.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use scippy_core::ProjectRelativePath;
use scippy_engine::{
    FileId, Grammar, Grammars, Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile, Target,
};

type Project = Vec<(String, String)>;

fn pack() -> Arc<Pack> {
    static PACK: OnceLock<Arc<Pack>> = OnceLock::new();
    Arc::clone(PACK.get_or_init(|| {
        let grammars = Grammars::new().with("rust", Grammar::new(tree_sitter_rust::LANGUAGE));
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/rust");
        let source = PackSource::read_dir(&dir).expect("the pack folder reads");
        Arc::new(Pack::load(&source, &grammars).expect("the pack loads"))
    }))
}

fn inventory(files: &Project) -> Inventory {
    let raw = files
        .iter()
        .map(|(path, text)| RawFile {
            path: ProjectRelativePath::new(path).expect("a project path"),
            bytes: text.as_bytes().to_vec(),
        })
        .collect();
    Inventory::new(pack(), raw).expect("no path twice")
}

/// `path:line text -> answer` for every reference, in the order of the files and of the code.
fn rows(inventory: &Inventory, order: &[FileId], reverse: bool) -> Vec<String> {
    let parsed = inventory.parse().expect("every file parses");
    let linked = LinkedFacts::link_in_order(parsed, order, reverse);
    let path = |file: FileId| inventory.file(file).path().as_str().to_owned();
    let line = |file: FileId, at: u32| {
        let before = &linked.file(file).text()[..at as usize];
        before.matches('\n').count() + 1
    };
    let mut rows = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let site = linked.site(id, one);
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => {
                    let first = e.sites()[0];
                    let d = linked.declaration(first).expect("a declaration");
                    let at = line(first.file(), d.name_span.start);
                    format!("{}@{}:{at}", d.name, path(first.file()))
                }
                Outcome::Resolved(Target::Module(f)) => format!("module {}", path(*f)),
                Outcome::Resolved(_) => "outside".to_owned(),
                Outcome::Ambiguous(several) => format!("one of {}", several.iter().count()),
                Outcome::Unresolved(reason) => reason.code().to_owned(),
            };
            let at = line(id, site.span.start);
            rows.push(format!("{}:{at} {} -> {answer}", path(id), site.text));
        }
    }
    rows
}

/// How many random projects a test makes. `SCIPPY_RANDOM_CASES` asks for more than the usual ones.
fn cases(usual: usize) -> usize {
    let asked = std::env::var("SCIPPY_RANDOM_CASES").ok();
    asked.map_or(usual, |n| n.parse().expect("a number"))
}

/// `SCIPPY_RANDOM_SEED` asks for other projects than the usual ones.
fn seeded(usual: u64) -> Rng {
    let asked = std::env::var("SCIPPY_RANDOM_SEED").ok();
    Rng(usual ^ asked.map_or(0, |n| n.parse().expect("a number")))
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn library(n: usize) -> (String, String) {
    let modules: String = (0..n).map(|i| format!("pub mod m{i};\n")).collect();
    ("src/lib.rs".to_owned(), modules)
}

const NAMES: [&str; 3] = ["Ax", "By", "Cz"];

/// A few modules with imports of names, of modules, and of everything, chosen at random.
fn random_project(rng: &mut Rng) -> Project {
    let n = 3 + rng.below(4);
    let mut files = vec![library(n)];
    for i in 0..n {
        let mut code = String::new();
        for _ in 0..1 + rng.below(4) {
            let (m, o, name) = (rng.below(n), rng.below(n), NAMES[rng.below(3)]);
            code.push_str(&match rng.below(9) {
                0 | 1 => format!("pub use crate::m{m}::{name};\n"),
                2..=4 => format!("pub use crate::m{m}::*;\n"),
                5 => format!("pub use crate::m{m}::m{o}::{name};\npub use crate::m{o};\n"),
                6 => format!("pub use super::m{m}::{{self as {name}, *}};\n"),
                7 => format!("pub struct {name};\nimpl {name} {{ pub fn new() {{}} }}\n"),
                _ => format!("pub fn {name}() {{}}\n"),
            });
        }
        code.push_str("fn go(a: Ax, b: By, c: Cz) { Ax::new(); By(); Cz::new(); }\n");
        files.push((format!("src/m{i}.rs"), code));
    }
    files
}

/// The answers of the plain order are the answers of every other order.
fn assert_one_answer(files: &Project, rng: &mut Rng) {
    let inventory = inventory(files);
    let mut order: Vec<FileId> = inventory.ids().collect();
    let base = rows(&inventory, &order, false);
    for turn in 0..5 {
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i + 1));
        }
        let other = rows(&inventory, &order, turn % 2 == 0);
        let differs: Vec<_> = base.iter().zip(&other).filter(|(a, b)| a != b).collect();
        assert!(differs.is_empty(), "{differs:#?} in {files:#?}");
    }
}

#[test]
fn random_projects_have_one_answer_in_every_order() {
    let mut rng = seeded(0x2545_f491_4f6c_dd1d);
    for _ in 0..cases(50) {
        let files = random_project(&mut rng);
        assert_one_answer(&files, &mut rng);
    }
}

/// The path of an import goes through a name that the import brings itself. The rounds of the cycle
/// have more than one end, and the end is the same for every first question.
#[test]
fn a_cycle_with_two_ends_has_one_answer_in_every_order() {
    const GO: &str = "fn go(a: Ax, b: By, c: Cz) { Ax::new(); By(); Cz::new(); }\n";
    let files = [
        (
            "src/lib.rs",
            "pub mod m0;\npub mod m1;\npub mod m2;\npub mod m3;\npub mod m4;\npub mod m5;\n",
        ),
        ("src/m0.rs", "pub fn Cz() {}\n"),
        (
            "src/m1.rs",
            "pub use crate::m0::By;\npub use super::m4::{self as Ax, *};\npub use crate::m4::m5::By;\npub use crate::m5;\npub use super::m2::{self as Cz, *};\n",
        ),
        ("src/m2.rs", "pub use crate::m1::*;\npub fn Ax() {}\n"),
        (
            "src/m3.rs",
            "pub use crate::m5::Cz;\npub use super::m1::{self as Cz, *};\npub use crate::m4::*;\n",
        ),
        (
            "src/m4.rs",
            "pub use crate::m2::Cz;\npub use crate::m5::*;\n",
        ),
        (
            "src/m5.rs",
            "pub use crate::m3::Cz;\npub use crate::m1::*;\n",
        ),
    ];
    let files = files
        .iter()
        .map(|(path, code)| ((*path).to_owned(), format!("{code}{GO}")))
        .collect();
    assert_one_answer(&files, &mut Rng(7));
}

#[test]
fn a_ring_of_100_modules_finds_its_one_declaration() {
    let n = 100;
    for star in [false, true] {
        let item = if star { "*" } else { "Ax" };
        let mut files = vec![library(n)];
        for i in 0..n {
            let (a, b) = ((i + 1) % n, (i + 2) % n);
            let own = if i == 7 { "pub struct Ax;\n" } else { "" };
            files.push((
                format!("src/m{i}.rs"),
                format!(
                    "{own}#[cfg(unix)]\npub use crate::m{a}::{item};\n#[cfg(windows)]\npub use crate::m{b}::{item};\nfn go(x: Ax) {{}}\n"
                ),
            ));
        }
        let inventory = inventory(&files);
        let order: Vec<FileId> = inventory.ids().collect();
        let start = Instant::now();
        let rows = rows(&inventory, &order, false);
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{star}: {:?}",
            start.elapsed()
        );
        let uses: Vec<_> = rows
            .iter()
            .filter(|r| r.contains(" Ax -> ") && !r.contains("use"))
            .collect();
        let right = uses
            .iter()
            .filter(|r| r.ends_with("Ax@src/m7.rs:1"))
            .count();
        assert_eq!(right, uses.len(), "{star}: {:#?}", &uses[..4]);
        eprintln!(
            "star {star}: {:?} for {} references",
            start.elapsed(),
            rows.len()
        );
    }
}

fn answers_of(code: &str) -> Vec<String> {
    let inventory = inventory(&vec![("src/lib.rs".to_owned(), code.to_owned())]);
    let order: Vec<FileId> = inventory.ids().collect();
    rows(&inventory, &order, false)
}

/// The head of an extension names its type. `Self` in it has no meaning.
#[test]
fn an_extension_of_self_ends() {
    for code in [
        "impl Self {}\n",
        "impl Self::Cz {}\n",
        "struct A;\nimpl A { fn f() { impl Self::Q {} } }\n",
    ] {
        let rows = answers_of(code);
        assert!(!rows.iter().any(|r| r.contains("module")), "{rows:#?}");
    }
}

#[test]
fn an_alias_of_itself_ends_in_time() {
    let mut code = "pub type A = A;\npub type B = C;\npub type C = B;\n".to_owned();
    for i in 0..400 {
        code.push_str(&format!("fn f{i}() {{ A::x; B::x; }}\n"));
    }
    let start = Instant::now();
    let rows = answers_of(&code);
    let parts: Vec<_> = rows.iter().filter(|r| r.contains(" x -> ")).collect();
    assert_eq!(parts.len(), 800);
    assert!(parts.iter().all(|r| r.ends_with("too-deep")), "{parts:#?}");
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

/// A chain of aliases of any length leads to its type.
#[test]
fn a_long_chain_of_aliases_leads_to_its_type() {
    let mut code = "pub struct T0;\nimpl T0 { pub fn go() {} }\n".to_owned();
    for i in 1..40 {
        code.push_str(&format!("pub type T{i} = T{};\n", i - 1));
    }
    code.push_str("fn f() { T39::go(); }\n");
    let rows = answers_of(&code);
    assert!(
        rows.iter().any(|r| r.ends_with(" go -> go@src/lib.rs:2")),
        "{rows:#?}"
    );
}
