//! Import cycles and type cycles: the time that they take, and whether the answers depend on the
//! order of the questions.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use scippy_engine::{
    FileId, Grammar, Grammars, Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile, Target,
};
use scippy_model::ProjectRelativePath;

fn pack() -> Arc<Pack> {
    static PACK: OnceLock<Arc<Pack>> = OnceLock::new();
    Arc::clone(PACK.get_or_init(|| {
        let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/python");
        let source = PackSource::read_dir(&dir).expect("the pack folder reads");
        Arc::new(Pack::load(&source, &grammars).expect("the pack loads"))
    }))
}

type Project = Vec<(String, String)>;

fn project(files: &[(&str, &str)]) -> Project {
    files
        .iter()
        .map(|(p, t)| ((*p).to_owned(), (*t).to_owned()))
        .collect()
}

fn inventory(files: &Project) -> Inventory {
    let raw = files
        .iter()
        .map(|(path, text)| RawFile {
            path: ProjectRelativePath::new(path).expect("a project path"),
            bytes: text.as_bytes().to_vec(),
        })
        .collect();
    static PACK: OnceLock<Arc<Pack>> = OnceLock::new();
    Inventory::new(PACK.get_or_init(pack).clone(), raw).expect("no path twice")
}

/// One row for every reference that is no part of an import statement, in the order of the files
/// and of the code, whatever order the link used: `path:line text -> answer`.
fn rows(inventory: &Inventory, order: &[FileId], reverse: bool) -> Vec<String> {
    let parsed = inventory.parse().expect("every file parses");
    let linked = LinkedFacts::link_in_order(parsed, order, reverse);
    let line = |file: FileId, at: u32| {
        linked.file(file).text()[..at as usize]
            .matches('\n')
            .count()
            + 1
    };
    let path = |file: FileId| inventory.file(file).path().as_str().to_owned();
    let mut rows = Vec::new();
    for id in inventory.ids() {
        for one in linked.references(id) {
            let site = linked.site(id, one);
            if site.role == scippy_model::Role::Import {
                continue;
            }
            let answer = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => {
                    let first = e.sites()[0];
                    let d = linked.declaration(first).expect("a declaration");
                    format!(
                        "resolved {}@{}:{}",
                        d.name,
                        path(first.file()),
                        line(first.file(), d.name_span.start)
                    )
                }
                Outcome::Resolved(Target::Module(f)) => format!("module {}", path(*f)),
                Outcome::Resolved(_) => "resolved other".to_owned(),
                Outcome::Ambiguous(_) => "ambiguous".to_owned(),
                Outcome::Unresolved(reason) => reason.code().to_owned(),
            };
            rows.push(format!(
                "{}:{} {} -> {answer}",
                path(id),
                line(id, site.span.start),
                site.text
            ));
        }
    }
    rows
}

fn run(files: &Project) -> Vec<String> {
    let inventory = inventory(files);
    let order: Vec<FileId> = inventory.ids().collect();
    rows(&inventory, &order, false)
}

/// The answer of the row that starts with `head`, such as `a.py:3 y`.
fn answer<'r>(rows: &'r [String], head: &str) -> &'r str {
    let head = format!("{head} -> ");
    rows.iter()
        .find_map(|r| r.strip_prefix(&head))
        .unwrap_or_else(|| panic!("no row {head} in {rows:#?}"))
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

/// The rows of the first order that differs from the plain order: the files forwards, backwards,
/// and shuffled, each with the references of a file in both directions.
fn order_difference(files: &Project, shuffles: usize, rng: &mut Rng) -> Option<Vec<String>> {
    let inventory = inventory(files);
    let plain: Vec<FileId> = inventory.ids().collect();
    let mut orders = vec![plain.clone(), plain.iter().rev().copied().collect()];
    for _ in 0..shuffles {
        let mut order = plain.clone();
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i + 1));
        }
        orders.push(order);
    }
    let base = rows(&inventory, &plain, false);
    for order in &orders {
        for reverse in [false, true] {
            let other = rows(&inventory, order, reverse);
            let differs: Vec<String> = base
                .iter()
                .zip(&other)
                .filter(|(a, b)| a != b)
                .map(|(a, b)| format!("{a}   ||   {b}"))
                .collect();
            if !differs.is_empty() {
                return Some(differs);
            }
        }
    }
    None
}

// 1. Import cycles and time.

#[derive(Clone, Copy, Debug)]
enum Kind {
    /// `try: from next import x / except ImportError: from after import x`
    Named,
    Star,
    /// Star imports in the even modules, named ones in the odd modules.
    Mix,
}

#[derive(Clone, Copy, Debug)]
enum Definition {
    None,
    /// The last module declares `x` and imports nothing.
    Leaf,
    /// The last module declares `x` and keeps its imports.
    Inside,
}

/// A ring: module `i` imports from `i + 1` and `i + 2`, and with `chords` also from two places
/// further on. Each module reads `x`.
fn ring(n: usize, kind: Kind, definition: Definition, chords: bool) -> Project {
    (0..n)
        .map(|i| {
            let mut targets = vec![(i + 1) % n, (i + 2) % n];
            if chords {
                targets.extend([(i + 5) % n, (i + n / 2) % n]);
            }
            let star = matches!(kind, Kind::Star) || matches!(kind, Kind::Mix) && i % 2 == 0;
            let mut code = String::new();
            if star {
                for t in &targets {
                    code.push_str(&format!("from m{t} import *\n"));
                }
            } else {
                // Each import is the fallback of the one before.
                let mut indent = String::new();
                for (k, t) in targets.iter().enumerate() {
                    let last = k + 1 == targets.len();
                    if !last {
                        code.push_str(&format!("{indent}try:\n"));
                    }
                    let step = if last { "" } else { "    " };
                    code.push_str(&format!("{indent}{step}from m{t} import x\n"));
                    if !last {
                        code.push_str(&format!("{indent}except ImportError:\n"));
                        indent.push_str("    ");
                    }
                }
            }
            if i + 1 == n {
                match definition {
                    Definition::None => {}
                    Definition::Leaf => code = "def x(): ...\n".to_owned(),
                    Definition::Inside => code.insert_str(0, "def x(): ...\n"),
                }
            }
            code.push_str("x\n");
            (format!("m{i}.py"), code)
        })
        .collect()
}

/// How many answers of each kind the references to `x` got.
fn tally(rows: &[String]) -> std::collections::BTreeMap<&str, usize> {
    let mut found = std::collections::BTreeMap::new();
    for row in rows.iter().filter(|r| r.contains(" x -> ")) {
        let answer = row.split(" -> ").nth(1).expect("an answer");
        *found.entry(answer).or_default() += 1;
    }
    found
}

/// Every ring ends in time, and every module of it has the same answer. A definition in the ring is
/// the answer. The limit is far above the time that a debug build takes: a second for them all.
fn rings_finish(n: usize, kind: Kind) {
    for definition in [Definition::None, Definition::Leaf, Definition::Inside] {
        for chords in [false, true] {
            let name = format!("n={n} {kind:?} def={definition:?} chords={chords}");
            let start = Instant::now();
            let rows = run(&ring(n, kind, definition, chords));
            let time = start.elapsed();
            assert!(time < Duration::from_secs(20), "{name}: {time:?}");
            let last = n - 1;
            let want = match (definition, kind) {
                (Definition::None, Kind::Star) => "glob-import-in-file".to_owned(),
                (Definition::None, _) => "cyclic".to_owned(),
                _ => format!("resolved x@m{last}.py:1"),
            };
            assert_eq!(
                tally(&rows).get(want.as_str()),
                Some(&n),
                "{name}: {:?}",
                tally(&rows)
            );
        }
    }
}

#[test]
fn named_import_cycles_end_in_time_with_one_answer() {
    rings_finish(24, Kind::Named);
    rings_finish(200, Kind::Named);
}

#[test]
fn star_import_cycles_end_in_time_with_one_answer() {
    rings_finish(24, Kind::Star);
    rings_finish(200, Kind::Star);
}

#[test]
fn mixed_import_cycles_end_in_time_with_one_answer() {
    rings_finish(24, Kind::Mix);
    rings_finish(200, Kind::Mix);
}

// 2. A star import on a cycle and an earlier star import.

fn assert_good(files: &[(&str, &str)], heads: &[&str]) {
    let mut files = files.to_vec();
    files.push(("good.py", "def y(): ...\n"));
    let rows = run(&project(&files));
    let wrong: Vec<String> = heads
        .iter()
        .map(|h| format!("{h} -> {}", answer(&rows, h)))
        .filter(|r| !r.ends_with("resolved y@good.py:1"))
        .collect();
    assert!(wrong.is_empty(), "y is good.y: {wrong:#?}");
}

const STARS_A: &str = "from good import *\nfrom b import *\ny\n";
const STARS_B: &str = "from a import *\ny\n";

#[test]
fn a_star_cycle_keeps_an_earlier_star_asked_from_the_modules() {
    assert_good(
        &[("a.py", STARS_A), ("b.py", STARS_B)],
        &["a.py:3 y", "b.py:2 y"],
    );
}

#[test]
fn a_star_cycle_keeps_an_earlier_star_asked_from_a_third_module() {
    for question in [
        "from a import y\ny\n",
        "from b import y\ny\n",
        "from a import *\ny\n",
        "from b import *\ny\n",
        "import a\na.y\n",
        "import b\nb.y\n",
    ] {
        assert_good(
            &[("a.py", STARS_A), ("b.py", STARS_B), ("q.py", question)],
            &["q.py:2 y"],
        );
    }
}

#[test]
fn a_module_that_star_imports_itself_keeps_an_earlier_star() {
    assert_good(
        &[("a.py", "from good import *\nfrom a import *\ny\n")],
        &["a.py:3 y"],
    );
}

#[test]
fn a_later_star_wins_over_a_cycle() {
    assert_good(
        &[
            ("a.py", "from b import *\nfrom good import *\ny\n"),
            ("b.py", STARS_B),
        ],
        &["a.py:3 y", "b.py:2 y"],
    );
}

// 3. The order of the questions near the depth limit.

/// A cycle of `c0` and `c1`, where `c1` also has a value that is `parens + 1` expressions deep.
fn deep_cycle(parens: usize, uses: &str) -> Project {
    let value = format!("{}A(){}", "(".repeat(parens), ")".repeat(parens));
    let code = format!(
        "class A:\n    def m(self): ...\nfor _ in []:\n    c0 = c1\n    c1 = c0\n    c1 = {value}\n{uses}"
    );
    project(&[("m.py", &code)])
}

#[test]
fn a_type_cycle_near_the_depth_limit_has_one_answer() {
    let mut differs = Vec::new();
    for parens in 240..=252 {
        let both = run(&deep_cycle(parens, "c0.m\nc1.m\n"));
        let swapped = run(&deep_cycle(parens, "c1.m\nc0.m\n"));
        let alone = run(&deep_cycle(parens, "c1.m\n"));
        let after_c0 = answer(&both, "m.py:8 m");
        let first = answer(&swapped, "m.py:7 m");
        let single = answer(&alone, "m.py:7 m");
        if after_c0 != first || first != single {
            differs.push(format!(
                "parens={parens}: c1.m after c0.m {after_c0}, c1.m first {first}, alone {single}"
            ));
        }
    }
    assert!(differs.is_empty(), "{differs:#?}");
}

// 4. A type that grows at each round of its cycle.

const WRAP: &str = "class A:\n    def wrap(self) -> \"A[Self]\": ...\n    def m(self): ...\na = A()\nfor _ in []:\n";

/// `a` and `b` are always an `A`. Only the arguments of the type grow, and a deep one is unknown.
#[test]
fn a_type_that_grows_has_one_answer_in_every_order() {
    let code = format!("{WRAP}    b = a.wrap()\n    a = b\n    a.m\n    b.m\n");
    let differs = order_difference(&project(&[("m.py", &code)]), 0, &mut Rng(1));
    assert!(differs.is_none(), "{differs:#?}");
}

/// Each round gives an `N` with other arguments. The types are too many to hold.
#[test]
fn a_type_that_grows_in_several_ways_ends_in_time() {
    let code = "class N:\n    def m0(self) -> \"N[Self, A]\": ...\n    def m1(self) -> \"N[Self, B]\": ...\n    def m2(self) -> \"N[Self, C]\": ...\nv = N()\nfor _ in []:\n    v = v.m0()\n    v = v.m1()\n    v = v.m2()\nv.m0\n";
    let start = Instant::now();
    let rows = run(&project(&[("m.py", code)]));
    assert_eq!(answer(&rows, "m.py:10 m0"), "too-deep");
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

// 5. What small import cycles give. An import inside the cycle adds nothing. The answer is what the
// cycle finds outside it, or `cyclic`.

const D: &str = "def x(): ...\n";

fn named(module: &str) -> String {
    format!("from {module} import x\n")
}

fn fallback(module: &str, other: &str) -> String {
    format!("try:\n    from {module} import x\nexcept ImportError:\n    from {other} import x\n")
}

/// A ring of `n` modules of one form, `def` replaces or precedes the last one, and `q.py` asks.
fn small_ring(n: usize, form: &str, definition: Definition) -> Project {
    let mut files: Project = (0..n)
        .map(|i| {
            let (a, b) = (format!("m{}", (i + 1) % n), format!("m{}", (i + 2) % n));
            let star = |m: &str| format!("from {m} import *\n");
            let mut code = match form {
                "named" => named(&a),
                "try" => fallback(&a, &b),
                "star" => star(&a),
                "stars" => star(&a) + &star(&b),
                _ if i % 2 == 0 => star(&a) + &named(&b),
                _ => fallback(&a, &b),
            };
            if i + 1 == n {
                match definition {
                    Definition::None => {}
                    Definition::Leaf => code = D.to_owned(),
                    Definition::Inside => code.insert_str(0, D),
                }
            }
            (format!("m{i}.py"), code + "x\n")
        })
        .collect();
    files.push(("q.py".to_owned(), "from m0 import x\nx\n".to_owned()));
    files
}

/// The answers for `x` in m0, m1, .. and q, in this order, for rings of 2, 3, and 5.
#[test]
fn small_rings_give_the_definition_that_they_hold() {
    const C: &str = "cyclic";
    const G: &str = "glob-import-in-file";
    const R: &str = "resolved";
    let same = |n: usize, a: &'static str| vec![a; n + 1];
    let mut wrong = Vec::new();
    for n in [2, 3, 5] {
        // Star imports alone bind no name: the module says that one can come from them, and `q` finds
        // that the module has none.
        let mut stars = same(n, G);
        stars[n] = "name-not-in-module";
        let mut table = Vec::new();
        for form in ["named", "try", "star", "stars", "mix"] {
            let none = if form.starts_with("star") {
                stars.clone()
            } else {
                same(n, C)
            };
            table.push((form, "None", none));
            let (mut inside, mut leaf) = (same(n, R), same(n, R));
            if (form, n) == ("mix", 2) {
                // `m0` imports the name from itself. That import binds the name, so the star import
                // before it does not count, and it finds nothing.
                inside = vec![C, "partly-outside", C];
                leaf = vec![C, R, C];
            }
            table.push((form, "Inside", inside));
            table.push((form, "Leaf", leaf));
        }
        for (form, definition, want) in table.drain(..) {
            let d = match definition {
                "None" => Definition::None,
                "Leaf" => Definition::Leaf,
                _ => Definition::Inside,
            };
            let got: Vec<String> = run(&small_ring(n, form, d))
                .iter()
                .filter(|r| r.contains(" x -> "))
                .map(|r| {
                    let a = r.split(" -> ").nth(1).expect("an answer");
                    a.split(' ').next().expect("a word").to_owned()
                })
                .collect();
            if got != want {
                wrong.push(format!("n={n} {form} {definition}: {got:?}, not {want:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Files as (path, text), and the answers as (row, answer).
type Case<'a> = (&'a [(&'a str, &'a str)], &'a [(&'a str, &'a str)]);

#[test]
fn small_import_cycles_give_what_the_program_finds() {
    let fall = |a, b| fallback(a, b) + "x\n";
    let (a_good, a_g1, b_g2) = (fall("b", "good"), fall("b", "g1"), fall("a", "g2"));
    let self_def = named("a") + D + "x\n";
    let compat = "try:\n    from b import x\nexcept ImportError:\n    def x(): ...\nx\n";
    let back = "from a import x\nx\n";
    let cases: &[Case<'_>] = &[
        // A star cycle with a named import as the back edge.
        (
            &[
                ("a.py", STARS_A),
                ("b.py", "from a import y\ny\n"),
                ("good.py", "def y(): ...\n"),
            ],
            &[
                ("a.py:3 y", "resolved y@good.py:1"),
                ("b.py:2 y", "resolved y@good.py:1"),
            ],
        ),
        // Fallbacks that reach a real definition.
        (
            &[("a.py", &a_good), ("b.py", back), ("good.py", D)],
            &[
                ("a.py:5 x", "resolved x@good.py:1"),
                ("b.py:2 x", "resolved x@good.py:1"),
            ],
        ),
        (
            &[("a.py", &a_g1), ("b.py", &b_g2), ("g1.py", D), ("g2.py", D)],
            &[("a.py:5 x", "ambiguous"), ("b.py:5 x", "ambiguous")],
        ),
        (
            &[("a.py", &self_def), ("q.py", back)],
            &[
                ("a.py:3 x", "resolved x@a.py:2"),
                ("q.py:2 x", "resolved x@a.py:2"),
            ],
        ),
        (
            &[("a.py", compat), ("b.py", back)],
            &[
                ("a.py:5 x", "resolved x@a.py:4"),
                ("b.py:2 x", "resolved x@a.py:4"),
            ],
        ),
        // Packages.
        (
            &[
                ("p/__init__.py", "from p import sub\nsub\n"),
                ("p/sub.py", "def f(): ...\n"),
                ("q.py", "from p import sub\nsub.f\n"),
            ],
            &[
                ("p/__init__.py:2 sub", "module p/sub.py"),
                ("q.py:2 sub", "module p/sub.py"),
                ("q.py:2 f", "resolved f@p/sub.py:1"),
            ],
        ),
        (
            &[
                ("p/__init__.py", "from . import sub\nsub\n"),
                ("p/sub.py", "from . import sub\nsub\n"),
            ],
            &[
                ("p/__init__.py:2 sub", "module p/sub.py"),
                ("p/sub.py:2 sub", "module p/sub.py"),
            ],
        ),
        (
            &[
                ("p/__init__.py", "from p.sub import *\nf\n"),
                ("p/sub.py", "from p import *\ndef f(): ...\n"),
                ("q.py", "from p import f\nf\n"),
            ],
            &[
                ("p/__init__.py:2 f", "resolved f@p/sub.py:2"),
                ("q.py:2 f", "resolved f@p/sub.py:2"),
            ],
        ),
        (
            &[
                ("p/__init__.py", "from p.sub import sub\nsub\n"),
                ("p/sub.py", "def sub(): ...\n"),
                ("q.py", "from p import sub\nsub\n"),
            ],
            &[
                ("p/__init__.py:2 sub", "resolved sub@p/sub.py:1"),
                ("q.py:2 sub", "resolved sub@p/sub.py:1"),
            ],
        ),
        (
            &[
                ("p/__init__.py", "from p.sub import x\nx\n"),
                ("p/sub.py", "from p import x\nx\n"),
                ("q.py", "from p import x\nx\nfrom p import sub\nsub\n"),
            ],
            &[
                ("p/__init__.py:2 x", "cyclic"),
                ("p/sub.py:2 x", "cyclic"),
                ("q.py:2 x", "cyclic"),
                ("q.py:4 sub", "module p/sub.py"),
            ],
        ),
        // A name that only a cycle of named imports binds is a submodule where one exists.
        (
            &[
                ("p/__init__.py", "from q import sub\nsub\n"),
                ("p/sub.py", "def f(): ...\n"),
                ("q.py", "from p import sub\nsub\n"),
            ],
            &[
                ("p/__init__.py:2 sub", "module p/sub.py"),
                ("q.py:2 sub", "module p/sub.py"),
            ],
        ),
        (
            &[
                ("a.py", "from b import x\n"),
                ("b.py", "from a import x\n"),
                ("q.py", "import a\na.x\nimport b\nb.x\n"),
            ],
            &[("q.py:2 x", "cyclic"), ("q.py:4 x", "cyclic")],
        ),
    ];
    let mut wrong = Vec::new();
    for (i, (files, wanted)) in cases.iter().enumerate() {
        let rows = run(&project(files));
        for (head, want) in *wanted {
            let got = answer(&rows, head);
            if got != *want {
                wrong.push(format!("case {i} {head}: {got}, not {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Random small projects.

const NAMES: [&str; 3] = ["x", "y", "z"];

fn random_project(rng: &mut Rng) -> Project {
    let n = 3 + rng.below(4);
    (0..n)
        .map(|i| {
            let mut code = String::new();
            for _ in 0..1 + rng.below(3) {
                let (m, o) = (rng.below(n), rng.below(n));
                let name = NAMES[rng.below(3)];
                code.push_str(&match rng.below(8) {
                    0 | 1 => format!("from m{m} import {name}\n"),
                    2..=4 => format!("from m{m} import *\n"),
                    5 => format!(
                        "try:\n    from m{m} import {name}\nexcept ImportError:\n    from m{o} import {name}\n"
                    ),
                    6 => format!("def {name}(): ...\n"),
                    _ => format!("import m{m}\nm{m}.{name}\n"),
                });
            }
            code.push_str("x\ny\nz\n");
            (format!("m{i}.py"), code)
        })
        .collect()
}

#[test]
fn random_projects_have_one_answer_in_every_order() {
    let mut rng = seeded(0x9e37_79b9_7f4a_7c15);
    let mut bad = Vec::new();
    for case in 0..cases(50) {
        let files = random_project(&mut rng);
        if let Some(differs) = order_difference(&files, 4, &mut rng) {
            bad.push((case, files, differs));
        }
    }
    let smallest = bad
        .iter()
        .min_by_key(|(_, files, _)| files.iter().map(|f| f.1.len()).sum::<usize>());
    assert!(
        smallest.is_none(),
        "{} projects differ; the smallest: {smallest:#?}",
        bad.len()
    );
}

// Random declarations that take their types from each other.

/// Variables, fields, classes and functions that name each other at random, in two modules.
fn random_types(rng: &mut Rng) -> Project {
    let mut files = Vec::new();
    for (own, other) in [("m", "n"), ("n", "m")] {
        let mut code = format!("from typing import Self\nfrom {other} import *\n");
        for class in 0..2 {
            let base = match rng.below(4) {
                0 => String::new(),
                1 => format!("({own}C{})", rng.below(2)),
                2 => format!("({other}C{})", rng.below(2)),
                _ => format!("(v{}.kind)", rng.below(5)),
            };
            let (a, b) = (rng.below(5), rng.below(2));
            let returns = ["Self", "\"mC0[Self]\"", "\"nC1 | mC1\"", "\"list[nC0]\""];
            let (go, iter) = (returns[rng.below(4)], returns[rng.below(4)]);
            code.push_str(&format!(
                "class {own}C{class}{base}:\n    kind = {other}C{b}\n    def __init__(self):\n        self.f = v{a}\n    def go(self) -> {go}: ...\n    def __iter__(self) -> {iter}: ...\n    def m{class}(self): ...\n"
            ));
        }
        code.push_str("for _ in []:\n");
        for _ in 0..3 + rng.below(6) {
            let (a, b, c) = (rng.below(5), rng.below(5), rng.below(2));
            code.push_str(&match rng.below(7) {
                0 => format!("    v{a} = {own}C{c}()\n"),
                1 => format!("    v{a} = {other}C{c}()\n"),
                2 => format!("    v{a} = v{b}\n"),
                3 => format!("    v{a} = v{b}.go()\n"),
                4 => format!("    v{a} = v{b}.f\n"),
                5 => format!("    for v{a} in v{b}: pass\n"),
                _ => format!("    v{a} = v{b}.kind()\n"),
            });
        }
        for v in 0..5 {
            code.push_str(&format!("v{v}.m0\nv{v}.m1\nv{v}.go().f\n"));
        }
        files.push((format!("{own}.py"), code));
    }
    files
}

#[test]
fn random_types_have_one_answer_in_every_order() {
    let mut rng = seeded(0x5851_f42d_4c95_7f2d);
    for case in 0..cases(30) {
        let files = random_types(&mut rng);
        let differs = order_difference(&files, 0, &mut rng);
        assert!(differs.is_none(), "case {case}: {differs:#?} in {files:#?}");
    }
}

/// A chain of assignments on top of a cycle, on both sides of the limit, with the uses in every
/// order of the depths.
#[test]
fn a_chain_on_a_cycle_near_the_depth_limit_has_one_answer() {
    for length in 122..=126 {
        let mut code = String::from(
            "class A:\n    def m(self): ...\nfor _ in []:\n    c0 = c2\n    c1 = c0\n    c2 = c1\n    c1 = A()\nx0 = c2\n",
        );
        for i in 1..=length {
            code.push_str(&format!("x{i} = x{}\n", i - 1));
        }
        let uses = ["c0", "x0", "c1", "c2"].map(str::to_owned);
        let deep = (length - 6..=length).map(|i| format!("x{i}"));
        let uses: Vec<String> = uses.into_iter().chain(deep).collect();
        for turn in 0..uses.len() {
            let mut turned = uses.clone();
            turned.rotate_left(turn);
            let mut text = code.clone();
            for name in &turned {
                text.push_str(&format!("{name}.m\n"));
            }
            let rows = run(&project(&[("m.py", &text)]));
            let found: std::collections::BTreeMap<&str, &str> = turned
                .iter()
                .map(String::as_str)
                .zip(rows.iter().rev().filter(|r| r.contains(" m -> ")).rev())
                .map(|(name, row)| (name, row.split(" -> ").nth(1).expect("an answer")))
                .collect();
            let limit = turned
                .iter()
                .filter(|n| found[n.as_str()] == "too-deep")
                .filter_map(|n| n.strip_prefix('x')?.parse::<usize>().ok())
                .min();
            let want = (length >= 124).then_some(124);
            assert_eq!(limit, want, "length {length}, first use {}", turned[0]);
        }
    }
}

/// Classes whose bases come from a value whose type needs the order of the classes. An answer can go
/// back to nothing here, so the rounds of the cycle have more than one end. The end is the same for
/// every first question.
#[test]
fn a_cycle_with_two_ends_has_one_answer_in_every_order() {
    let files = project(&[
        (
            "m.py",
            r#"from typing import Self
from n import *
class mC0(mC1):
    kind = nC1
    def __init__(self):
        self.f = v3
    def go(self) -> "mC0[Self]": ...
    def __iter__(self) -> "list[nC0]": ...
    def m0(self): ...
class mC1(v3.kind):
    kind = nC0
    def __init__(self):
        self.f = v3
    def go(self) -> Self: ...
    def __iter__(self) -> Self: ...
    def m1(self): ...
for _ in []:
    for v0 in v2: pass
    v1 = nC1()
    v0 = v1.kind()
v0.m0
v0.m1
v0.go().f
v1.m0
v1.m1
v1.go().f
v2.m0
v2.m1
v2.go().f
v3.m0
v3.m1
v3.go().f
v4.m0
v4.m1
v4.go().f
"#,
        ),
        (
            "n.py",
            r#"from typing import Self
from m import *
class nC0(v4.kind):
    kind = mC1
    def __init__(self):
        self.f = v2
    def go(self) -> "mC0[Self]": ...
    def __iter__(self) -> "nC1 | mC1": ...
    def m0(self): ...
class nC1(v3.kind):
    kind = mC0
    def __init__(self):
        self.f = v1
    def go(self) -> Self: ...
    def __iter__(self) -> Self: ...
    def m1(self): ...
for _ in []:
    v3 = nC0()
    for v2 in v2: pass
    v2 = v3.kind()
    v4 = nC1()
v0.m0
v0.m1
v0.go().f
v1.m0
v1.m1
v1.go().f
v2.m0
v2.m1
v2.go().f
v3.m0
v3.m1
v3.go().f
v4.m0
v4.m1
v4.go().f
"#,
        ),
    ]);
    let differs = order_difference(&files, 4, &mut Rng(7));
    assert!(differs.is_none(), "{differs:#?}");
}
