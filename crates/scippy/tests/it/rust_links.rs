//! The links of a Rust workspace: paths, imports, modules, crates, patterns, and members.

use std::fs;

use protobuf::Message;
use scippy::Scippy;
use scippy_model::{AmbiguityKind, Outcome, Snapshot};

/// A small workspace: the crate `app` uses the crate `core-lib` through the workspace table, and
/// a crate from outside the project that has the name of a file of `app`.
const WORKSPACE: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[workspace]\nmembers = [\"app\", \"core\"]\n\n[workspace.dependencies]\ncore-lib = { path = \"core\" }\n",
    ),
    (
        "core/Cargo.toml",
        "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
    ),
    (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ncore-lib = { workspace = true }\nlog = \"0.4\"\n",
    ),
];

struct Index {
    snapshot: Snapshot,
    scip: scip::types::Index,
    dir: tempfile::TempDir,
}

type Range = (u32, u32, u32);

/// The line and the columns of an occurrence. Every name here stands on one line.
fn range_of(occurrence: &scip::types::Occurrence) -> Range {
    use scip::types::occurrence::Typed_range::{MultiLineRange, SingleLineRange};
    let all = match &occurrence.typed_range {
        Some(SingleLineRange(r)) => [r.line, r.start_character, r.end_character],
        Some(MultiLineRange(r)) => [r.start_line, r.start_character, r.end_character],
        Some(_) => panic!("an unknown range"),
        None => [
            occurrence.range[0],
            occurrence.range[1],
            occurrence.range[2],
        ],
    };
    (all[0] as u32, all[1] as u32, all[2] as u32)
}

impl Index {
    fn of(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let indexed = Scippy::open(dir.path()).index().expect("rust index");
        Self {
            snapshot: indexed.snapshot().clone(),
            scip: scip::types::Index::parse_from_bytes(indexed.result().scip_bytes().unwrap())
                .unwrap(),
            dir,
        }
    }

    /// The target of the reference at the place that `code` shows: `<<name>>` in a part of the
    /// text of the file that occurs once. The target is `path:line`, `path` for a module with its
    /// own file, `outside`, or `none`.
    fn target(&self, path: &str, code: &str) -> String {
        let mut files = self.snapshot.files.iter();
        let file = files.find(|f| f.path.as_str() == path).expect(path);
        let source = fs::read_to_string(self.dir.path().join(file.path.as_str())).unwrap();
        let (open, close) = (code.find("<<").unwrap(), code.rfind(">>").unwrap());
        let plain = format!(
            "{}{}{}",
            &code[..open],
            &code[open + 2..close],
            &code[close + 2..]
        );
        assert_eq!(source.matches(&plain).count(), 1, "{plain} in {path}");
        let start = source.find(&plain).unwrap() + open;
        let before = &source[..start];
        let line = before.matches('\n').count() as u32;
        let column = (start - before.rfind('\n').map_or(0, |i| i + 1)) as u32;
        let wanted = (line, column, column + (close - open - 2) as u32);
        let mut places: Vec<String> = Vec::new();
        for document in self
            .scip
            .documents
            .iter()
            .filter(|d| d.relative_path == path)
        {
            for occurrence in &document.occurrences {
                if range_of(occurrence) == wanted && occurrence.symbol_roles & 1 == 0 {
                    places.extend(self.definitions(path, &occurrence.symbol));
                }
            }
        }
        places.sort();
        places.dedup();
        match places.as_slice() {
            [] => "none".to_owned(),
            [one] => one.clone(),
            several => several.join(" "),
        }
    }

    /// Where the symbol that the code at `path` names is defined.
    fn definitions(&self, path: &str, symbol: &str) -> Vec<String> {
        let mut found = Vec::new();
        for document in &self.scip.documents {
            if symbol.starts_with("local ") && document.relative_path != path {
                continue;
            }
            for occurrence in &document.occurrences {
                if occurrence.symbol == symbol && occurrence.symbol_roles & 1 == 1 {
                    let (line, start, end) = range_of(occurrence);
                    found.push(if (line, start, end) == (0, 0, 0) {
                        document.relative_path.clone()
                    } else {
                        format!("{}:{}", document.relative_path, line + 1)
                    });
                }
            }
        }
        if found.is_empty() {
            found.push("outside".to_owned());
        }
        found
    }
}

fn single(text: &str) -> Index {
    Index::of(&[("src/lib.rs", text)])
}

/// Check the target of each place of `src/lib.rs`.
fn check(index: &Index, path: &str, cases: &[(&str, &str)]) {
    for (code, want) in cases {
        assert_eq!(&index.target(path, code), want, "{code}");
    }
}

#[test]
fn blank_lines_at_the_top_do_not_hide_the_names_of_a_module() {
    let index = Index::of(&[
        ("src/lib.rs", "\n\nmod a;\nfn f() {\n    a::g();\n}\n"),
        ("src/a.rs", "\n\npub fn g() {\n    super::f();\n}\n"),
    ]);
    check(&index, "src/lib.rs", &[("a::<<g>>()", "src/a.rs:3")]);
    check(&index, "src/a.rs", &[("super::<<f>>()", "src/lib.rs:4")]);
}

#[test]
fn a_crate_links_to_another_crate_of_the_workspace() {
    let mut files = WORKSPACE.to_vec();
    files.extend([
        ("core/src/lib.rs", "mod shape;\npub use shape::{Shape as Form, area};\npub mod deep;\n"),
        (
            "core/src/shape.rs",
            "pub struct Shape {\n    pub side: u32,\n}\n\nimpl Shape {\n    pub fn new() -> Self {\n        Shape { side: 1 }\n    }\n}\n\npub fn area() {}\n",
        ),
        ("core/src/deep.rs", "pub fn dive() {}\n"),
        ("app/src/log.rs", "pub fn info() {}\n"),
        (
            "app/src/lib.rs",
            "mod log;\nuse core_lib::{Form, area, deep::{self, dive}};\nuse ::log::info;\n\npub fn run() {\n    let form = Form::new();\n    area();\n    deep::dive();\n    dive();\n    info();\n    core_lib::area( );\n    serde::to_string();\n}\n",
        ),
        ("app/tests/it.rs", "use app::run;\n\n#[test]\nfn t() {\n    run();\n}\n"),
    ]);
    let index = Index::of(&files);
    check(
        &index,
        "app/src/lib.rs",
        &[
            ("use <<core_lib>>::{", "core/src/lib.rs"),
            ("{<<Form>>, area", "core/src/shape.rs:1"),
            ("{Form, <<area>>,", "core/src/shape.rs:11"),
            ("<<deep>>::{self, dive}", "core/src/deep.rs"),
            ("::{self, <<dive>>}", "core/src/deep.rs:1"),
            ("let form = <<Form>>::new()", "core/src/shape.rs:1"),
            ("let form = Form::<<new>>()", "core/src/shape.rs:6"),
            ("    <<area>>();", "core/src/shape.rs:11"),
            ("    <<deep>>::dive();", "core/src/deep.rs"),
            ("deep::<<dive>>();", "core/src/deep.rs:1"),
            ("    <<dive>>();", "core/src/deep.rs:1"),
            ("core_lib::<<area>>( )", "core/src/shape.rs:11"),
            // The crate `log` lies outside the project, and the file `log.rs` is another module.
            ("mod <<log>>;", "app/src/log.rs"),
            ("::log::<<info>>;", "outside"),
            ("    <<info>>();", "outside"),
            // The manifest does not name this crate.
            ("    serde::<<to_string>>();", "none"),
        ],
    );
    check(
        &index,
        "app/tests/it.rs",
        &[
            ("use <<app>>::run", "app/src/lib.rs"),
            ("    <<run>>();", "app/src/lib.rs:5"),
        ],
    );
}

#[test]
fn paths_walk_the_tree_of_modules() {
    let index = Index::of(&[
        (
            "src/lib.rs",
            "mod a;\nmod b {\n    pub fn f() {}\n    pub mod c {\n        pub fn g() {\n            super::f();\n            super::super::top();\n            top();\n        }\n    }\n}\nfn top() {}\n#[path = \"odd/name.rs\"]\nmod other;\nfn h() {\n    b::c::g();\n    self::top( );\n    other::o();\n    a::hidden();\n    a::inner::x();\n}\n",
        ),
        (
            "src/a.rs",
            "pub mod inner;\nfn hidden() {}\npub fn y() {\n    hidden();\n    crate::a::y( );\n}\n",
        ),
        (
            "src/a/inner.rs",
            "use super::hidden;\npub fn x() {\n    hidden();\n}\n",
        ),
        ("src/odd/name.rs", "pub fn o() {}\n"),
        ("src/a/stray.rs", "pub fn x() {}\n"),
    ]);
    check(
        &index,
        "src/lib.rs",
        &[
            ("super::<<f>>()", "src/lib.rs:3"),
            ("super::super::<<top>>()", "src/lib.rs:12"),
            // A module does not see the names of the module around it.
            ("            <<top>>();", "none"),
            ("b::<<c>>::g()", "src/lib.rs:4"),
            ("b::c::<<g>>()", "src/lib.rs:5"),
            ("self::<<top>>( )", "src/lib.rs:12"),
            ("mod <<other>>;", "src/odd/name.rs"),
            ("other::<<o>>()", "src/odd/name.rs:1"),
            ("a::<<hidden>>()", "none"),
            ("a::<<inner>>::x()", "src/a/inner.rs"),
            ("a::inner::<<x>>()", "src/a/inner.rs:2"),
        ],
    );
    check(
        &index,
        "src/a.rs",
        &[
            ("    <<hidden>>();", "src/a.rs:2"),
            ("a::<<y>>( )", "src/a.rs:3"),
        ],
    );
    check(
        &index,
        "src/a/inner.rs",
        &[
            ("super::<<hidden>>;", "src/a.rs:2"),
            ("    <<hidden>>();", "src/a.rs:2"),
        ],
    );
}

#[test]
fn a_star_import_brings_what_the_importing_module_can_see() {
    let index = Index::of(&[
        (
            "src/lib.rs",
            "mod a;\nuse a::*;\nuse Kind::*;\nenum Kind {\n    One,\n}\nfn own() {}\nfn f() {\n    open();\n    closed();\n    again();\n    own();\n    let k = One;\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    fn t() {\n        own( );\n        open( );\n    }\n}\n",
        ),
        (
            "src/a.rs",
            "pub fn open() {}\nfn closed() {}\npub fn own() {}\nmod b;\npub use b::*;\n",
        ),
        ("src/a/b.rs", "pub fn again() {}\n"),
    ]);
    check(
        &index,
        "src/lib.rs",
        &[
            ("    <<open>>();", "src/a.rs:1"),
            ("    <<closed>>();", "none"),
            ("    <<again>>();", "src/a/b.rs:1"),
            ("    <<own>>();", "src/lib.rs:7"),
            ("let k = <<One>>;", "src/lib.rs:5"),
            ("        <<own>>( );", "src/lib.rs:7"),
            ("        <<open>>( );", "src/a.rs:1"),
        ],
    );
}

#[test]
fn an_import_never_finds_its_own_name() {
    let index = Index::of(&[
        (
            "src/lib.rs",
            "mod a;\npub use a::a;\npub use a::X;\nuse thiserror::Error;\nenum Error {\n    Bad,\n}\nfn f() -> Error {\n    a();\n    Error::Bad\n}\n",
        ),
        ("src/a.rs", "pub fn a() {}\npub struct X;\n"),
    ]);
    check(
        &index,
        "src/lib.rs",
        &[
            ("use <<a>>::a;", "src/a.rs"),
            ("use a::<<a>>;", "src/a.rs:1"),
            ("use a::<<X>>;", "src/a.rs:2"),
            ("    <<a>>();", "src/a.rs:1"),
            // The import brings a macro: the file declares the type itself.
            ("-> <<Error>> {", "src/lib.rs:5"),
            ("Error::<<Bad>>", "src/lib.rs:6"),
        ],
    );
}

#[test]
fn a_pattern_binds_its_names_and_reads_its_types() {
    let index = single(
        "fn x() {}\nconst MAX: u32 = 1;\nenum E {\n    V(u32),\n    N { x: u32 },\n    MAX2,\n}\nfn f(e: E, o: Option<u32>) {\n    let (x, y) = two(x);\n    g(x, y);\n    if let Some(x) = o && x > 0 {\n        h(x);\n    } else {\n        i(x);\n    }\n    for x in list(x) {\n        j(x);\n    }\n    match e {\n        E::V(x) | E::N { x } if k(x) => l(x),\n        E::MAX2 => m(x),\n        MAX => n(x),\n    }\n    let c = |x| o(x);\n    p(x);\n    let x = q(x);\n    r(x);\n    fn inner() {\n        x( );\n    }\n}\n",
    );
    check(
        &index,
        "src/lib.rs",
        &[
            ("two(<<x>>)", "src/lib.rs:1"),
            ("g(<<x>>, y)", "src/lib.rs:9"),
            ("g(x, <<y>>)", "src/lib.rs:9"),
            ("&& <<x>> > 0", "src/lib.rs:11"),
            ("h(<<x>>)", "src/lib.rs:11"),
            ("i(<<x>>)", "src/lib.rs:9"),
            ("list(<<x>>)", "src/lib.rs:9"),
            ("j(<<x>>)", "src/lib.rs:16"),
            ("k(<<x>>)", "src/lib.rs:20"),
            ("l(<<x>>)", "src/lib.rs:20"),
            ("E::<<V>>(x)", "src/lib.rs:4"),
            ("m(<<x>>)", "src/lib.rs:9"),
            ("        <<MAX>> => n", "src/lib.rs:2"),
            ("n(<<x>>)", "src/lib.rs:9"),
            ("|x| o(<<x>>)", "src/lib.rs:24"),
            ("p(<<x>>)", "src/lib.rs:9"),
            ("q(<<x>>)", "src/lib.rs:9"),
            ("r(<<x>>)", "src/lib.rs:26"),
            // A nested function does not see the variables around it.
            ("        <<x>>( );", "src/lib.rs:1"),
        ],
    );
}

#[test]
fn the_parts_of_a_type_are_reached_through_the_type() {
    let index = single(
        "struct T;\nfn name() {}\nstruct S<T> {\n    name: T,\n}\ntrait Show {\n    fn show(&self);\n    fn twice(&self) {\n        self.show();\n    }\n}\nimpl<T> S<T> {\n    const LIMIT: u32 = 1;\n    fn make(name: T) -> Self {\n        name();\n        Self { name }\n    }\n    fn name(&self) -> &T {\n        &self.name\n    }\n    fn all(&self) {\n        self.name();\n        self.show();\n        self.twice();\n        Self::LIMIT;\n        other.name( );\n    }\n}\nimpl<T> Show for S<T> {\n    fn show(&self) {}\n}\ntype Alias = S<u8>;\nfn f() {\n    let s = Alias::make(1);\n    let t = S { name: 2 };\n    <S<u8> as Show>::show(&s);\n    make();\n}\nimpl Show for Vec<u8> {\n    fn show(&self) {\n        self.show( );\n    }\n}\n",
    );
    check(
        &index,
        "src/lib.rs",
        &[
            // The type parameter hides the struct.
            ("    name: <<T>>,", "src/lib.rs:3"),
            ("make(name: <<T>>)", "src/lib.rs:12"),
            ("-> <<Self>> {", "src/lib.rs:3"),
            ("        <<name>>();", "src/lib.rs:14"),
            ("&self.<<name>>\n", "src/lib.rs:4"),
            ("        self.<<name>>();", "src/lib.rs:18"),
            (
                "    fn all(&self) {\n        self.name();\n        self.<<show>>();",
                "src/lib.rs:30",
            ),
            ("        self.<<twice>>();", "src/lib.rs:8"),
            ("Self::<<LIMIT>>", "src/lib.rs:13"),
            // The type of `other` is not known.
            ("other.<<name>>( )", "none"),
            ("Alias::<<make>>(1)", "src/lib.rs:14"),
            ("S { <<name>>: 2 }", "src/lib.rs:4"),
            ("<S<u8> as Show>::<<show>>(", "src/lib.rs:7"),
            ("    <<make>>();", "none"),
            // `Vec` can have a method of that name, and it would win.
            ("self.<<show>>( )", "none"),
        ],
    );
}

#[test]
fn the_text_of_a_macro_call_is_read_with_care() {
    let index = single(
        "struct P {\n    a: u32,\n}\nfn a() {}\nfn v() {}\nimpl P {\n    fn f(&self, v: u32) {\n        w!(\"{}\", self.a);\n        w!(v, x.a);\n        w!(list.map(|v| g(v)));\n        w!(list.map(|v| h(v)), i(v));\n        w!({ let v = j(v); k(v) });\n        w!(P { a: 1 }, a = 2);\n        w!(crate::a());\n        w!(f::< P >(v ));\n        w!(|_| l(v));\n    }\n}\n",
    );
    check(
        &index,
        "src/lib.rs",
        &[
            ("self.<<a>>)", "src/lib.rs:2"),
            ("w!(<<v>>, x.a)", "src/lib.rs:7"),
            ("w!(v, x.<<a>>)", "none"),
            ("g(<<v>>)", "src/lib.rs:10"),
            ("h(<<v>>)", "src/lib.rs:11"),
            ("i(<<v>>)", "src/lib.rs:7"),
            ("j(<<v>>)", "src/lib.rs:7"),
            ("k(<<v>>)", "src/lib.rs:12"),
            ("w!(<<P>> { a", "src/lib.rs:1"),
            ("P { <<a>>: 1", "src/lib.rs:2"),
            ("<<a>> = 2", "none"),
            ("crate::<<a>>()", "src/lib.rs:4"),
            ("f::< <<P>> >(v )", "src/lib.rs:1"),
            ("|_| l(<<v>>)", "src/lib.rs:7"),
        ],
    );
}

/// The symbols of a crate: one for each thing, also for a name that a later `let` hides.
#[test]
fn two_traits_that_give_one_name_compete_and_are_no_union() {
    let index = single(
        "struct A;\ntrait T {\n    fn go();\n}\ntrait U {\n    fn go();\n}\nimpl T for A {\n    fn go() {}\n}\nimpl U for A {\n    fn go() {}\n}\nfn f() {\n    A::go();\n}\n",
    );
    let references = index.snapshot.files.iter().flat_map(|f| &f.references);
    let kinds: Vec<AmbiguityKind> = references
        .filter_map(|r| match &r.outcome {
            Outcome::Ambiguous { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [AmbiguityKind::Competing]);
}

#[test]
fn each_declaration_has_its_own_symbol() {
    let index = Index::of(&[
        (
            "src/lib.rs",
            "struct A;\nstruct B;\nimpl A {\n    fn new() {}\n}\nimpl B {\n    fn new() {}\n}\nimpl Clone for A {\n    fn new() {}\n}\nfn f(k: u8) {\n    let k = 1;\n    let k = 2;\n    let (A(z) | B(z)) = k;\n}\nmod m {\n    fn new() {}\n}\nmod other {\n    fn new() {}\n}\n",
        ),
        // A build uses this file or the module in `lib.rs`. The index holds both.
        ("src/lib/other.rs", "fn new() {}\n"),
    ]);
    let count = |name: &str| {
        let all = index.snapshot.entities.iter();
        all.filter(|e| e.name == name).count()
    };
    assert_eq!(count("new"), 6);
    assert_eq!(count("k"), 3);
    assert_eq!(count("z"), 1);
}

/// The methods of an `impl` block whose type arguments are just its own parameters stand under the
/// type. Any other block keeps the arguments in its name.
#[test]
fn a_block_with_only_its_own_parameters_names_its_parts_under_the_type() {
    let index = single(
        "struct S<T>(T);
struct R<'a, T, const N: usize>(&'a [T; N]);
struct P<A, B>(A, B);
struct U;
impl<T> S<T> {
    fn plain(&self) {}
}
impl<V: Clone> S<V> where V: Copy {
    fn bounded(&self) {}
}
impl<'a, T, const N: usize> R<'a, T, N> {
    fn all_kinds(&self) {}
}
impl<T, const N: usize> R<'_, T, N> {
    fn elided(&self) {}
}
impl R<'_, U, 3> {
    fn concrete_beside_elided(&self) {}
}
impl<A, B> P<B, A> {
    fn swapped(&self) {}
}
impl<
    // A comment.
    #[cfg(all())] A, /* b */
    B,
> P<
    /* a */ A,
    B, // b
> {
    fn commented(&self) {}
}
impl<r#type> S<r#type> {
    fn raw(&self) {}
}
mod m {
    impl<T> super::S<T> {
        fn from_parent(&self) {}
    }
}
impl S<u8> {
    fn concrete(&self) {}
}
impl S<U> {
    fn real_type(&self) {}
}
impl<T> S<Vec<T>> {
    fn nested(&self) {}
}
impl<T> R<'static, T, 3> {
    fn fixed(&self) {}
}
impl<A> P<A, A> {
    fn twice(&self) {}
}
impl<A> P<A, u8> {
    fn partly(&self) {}
}
impl<T> Drop for S<T> {
    fn drop(&mut self) {}
}
",
    );
    let occurrences = index.scip.documents.iter().flat_map(|d| &d.occurrences);
    let mut methods: Vec<&str> = occurrences
        .filter(|o| o.symbol_roles & 1 == 1 && o.symbol.ends_with("()."))
        .map(|o| o.symbol.split_once("src/lib/").expect("a symbol").1)
        .collect();
    methods.sort_unstable();
    let mut want = [
        "S#plain().",
        "S#bounded().",
        "R#all_kinds().",
        "R#elided().",
        "`R<'_, U, 3>`#concrete_beside_elided().",
        "P#swapped().",
        "P#commented().",
        "S#raw().",
        "m/`super::S`#from_parent().",
        "`S<u8>`#concrete().",
        "`S<U>`#real_type().",
        "`S<Vec<T>>`#nested().",
        "`R<'static, T, 3>`#fixed().",
        "`P<A, A>`#twice().",
        "`P<A, u8>`#partly().",
        "`<S<T> as Drop>`#drop().",
    ];
    want.sort_unstable();
    assert_eq!(methods, want);
}

/// Each way that the code writes the type of a value: the calls on it lead to the type's parts.
#[test]
fn a_value_links_to_the_parts_of_its_written_type() {
    let index = single(
        r#"use std::sync::Arc;
pub struct A { pub next: Box<A>, pub name: u8 }
impl A {
    pub fn new() -> Self { todo!() }
    pub fn run(&self) {}
    pub fn name(&self) {}
    pub fn maybe() -> Option<A> { None }
    pub fn tried() -> Result<Self, ()> { todo!() }
    pub async fn later() -> A { todo!() }
}
pub struct Pair(u8);
impl Pair { pub fn run(&self) {} }
type Shared = Arc<A>;
type Fallible<T> = Result<T, ()>;
fn give() -> &'static A { todo!() }
fn fallible() -> Fallible<A> { todo!() }
async fn f(p: &A, q: &mut Box<A>, s: Shared) -> Result<(), ()> {
    p.run(/*param*/);
    q.run(/*boxed*/);
    s.run(/*alias*/);
    p.next.run(/*field*/);
    p.name(/*method*/);
    let _ = p.name/*read*/;
    let t: A = todo!();
    t.run(/*typed*/);
    let l = A { next: todo!(), name: 0 };
    l.run(/*literal*/);
    let c = A::new();
    c.run(/*constructed*/);
    let u = Pair(1);
    u.run(/*tuple*/);
    give().run(/*returned*/);
    A::new().next.run(/*chain*/);
    A::tried()?.run(/*tried*/);
    fallible()?.run(/*aliased*/);
    A::maybe().expect("x").run(/*expected*/);
    A::later().await.run(/*awaited*/);
    A::later().run(/*future*/);
    c.clone().run(/*cloned*/);
    s.clone().run(/*cloned_arc*/);
    assert!(p.run(/*in_macro*/) == ());
    w!("{}", p.next.run(/*macro_chain*/));
    w!("{}", c.name);
    Ok(())
}
"#,
    );
    let run = "src/lib.rs:5";
    check(
        &index,
        "src/lib.rs",
        &[
            ("p.<<run>>(/*param*/)", run),
            ("q.<<run>>(/*boxed*/)", run),
            ("s.<<run>>(/*alias*/)", run),
            ("p.<<next>>.run(/*field*/)", "src/lib.rs:2"),
            ("p.next.<<run>>(/*field*/)", run),
            ("p.<<name>>(/*method*/)", "src/lib.rs:6"),
            ("p.<<name>>/*read*/", "src/lib.rs:2"),
            ("t.<<run>>(/*typed*/)", run),
            ("l.<<run>>(/*literal*/)", run),
            ("c.<<run>>(/*constructed*/)", run),
            ("u.<<run>>(/*tuple*/)", "src/lib.rs:12"),
            ("give().<<run>>(/*returned*/)", run),
            ("A::new().next.<<run>>(/*chain*/)", run),
            ("A::tried()?.<<run>>(/*tried*/)", run),
            ("fallible()?.<<run>>(/*aliased*/)", run),
            ("expect(\"x\").<<run>>(/*expected*/)", run),
            ("A::later().await.<<run>>(/*awaited*/)", run),
            // The call gives a future, which has no such method.
            ("A::later().<<run>>(/*future*/)", "none"),
            ("c.clone().<<run>>(/*cloned*/)", run),
            ("s.clone().<<run>>(/*cloned_arc*/)", run),
            ("p.<<run>>(/*in_macro*/)", run),
            // The text of a macro is read only at the start of an argument.
            ("p.next.<<run>>(/*macro_chain*/)", "none"),
            ("c.<<name>>);", "src/lib.rs:2"),
        ],
    );
}

/// Places where a name alone would lead to a wrong method.
#[test]
fn a_value_of_an_unsure_type_links_to_nothing() {
    let index = single(
        r#"use std::ops::Deref;
use std::sync::Arc;
pub struct A;
impl A {
    pub fn new() -> Self { A }
    pub fn run(&self) {}
    pub fn len(&self) -> usize { 0 }
    pub fn clone(&self) -> A { A }
    pub fn maybe() -> Option<A> { None }
}
pub struct B;
impl B { pub fn run(&self) {} }
pub struct Inner;
impl Inner { pub fn run(&self) {} }
pub struct Wrapper(Inner);
impl Deref for Wrapper { type Target = Inner; fn deref(&self) -> &Inner { &self.0 } }
pub trait Tr {
    fn go(&self) {}
    fn same(&self) -> Self;
    fn twice(&self) { self.go(/*own*/); }
}
impl Tr for A {}
fn opaque<T>(x: T) -> T { x }
pub struct Held<T: Tr> { item: T }
fn f<T: Tr>(x: A, o: Option<B>, v: Vec<B>, w: Wrapper, a: Arc<A>, t: T, d: Box<dyn Tr>, av: Vec<A>, h: Held<A>) {
    let x = opaque(x);
    x.run(/*shadow*/);
    v.iter().for_each(|x| x.run(/*closure*/));
    match o { Some(x) => x.run(/*match*/), None => {} }
    if let Some(x) = o { x.run(/*if_let*/); }
    for x in v { x.run(/*for*/); }
    w.run(/*deref*/);
    a.clone(/*arc*/);
    t.go(/*bound*/);
    d.go(/*dyn*/);
    av.len(/*vec*/);
    A::maybe().clone(/*option*/);
    A::maybe().run(/*no_unwrap*/);
    A::maybe().unwrap().run(/*unwrap*/);
    A::same(&x).run(/*implementer*/);
    h.item.go(/*open_field*/);
    let y: A = todo!();
    assert!(y.len(/*macro*/) == 0);
    if let Some(y) = o { println!("{}", y.run(/*macro_shadow*/)); }
    assert!(v.iter().all(|y| { y.run(/*macro_closure*/); true }));
    println!("{:?}", ((|y: B| y.run(/*typed_closure*/))(B), 1));
}
"#,
    );
    let none = "none";
    check(
        &index,
        "src/lib.rs",
        &[
            ("self.<<go>>(/*own*/)", "src/lib.rs:18"),
            ("x.<<run>>(/*shadow*/)", none),
            ("x.<<run>>(/*closure*/)", none),
            ("x.<<run>>(/*match*/)", none),
            ("x.<<run>>(/*if_let*/)", none),
            ("x.<<run>>(/*for*/)", none),
            ("w.<<run>>(/*deref*/)", none),
            ("a.<<clone>>(/*arc*/)", none),
            ("t.<<go>>(/*bound*/)", "src/lib.rs:18"),
            ("d.<<go>>(/*dyn*/)", "src/lib.rs:18"),
            ("av.<<len>>(/*vec*/)", none),
            ("A::maybe().<<clone>>(/*option*/)", none),
            ("A::maybe().<<run>>(/*no_unwrap*/)", none),
            ("unwrap().<<run>>(/*unwrap*/)", "src/lib.rs:6"),
            ("A::same(&x).<<run>>(/*implementer*/)", none),
            ("h.item.<<go>>(/*open_field*/)", none),
            ("y.<<len>>(/*macro*/)", "src/lib.rs:7"),
            ("y.<<run>>(/*macro_shadow*/)", none),
            ("y.<<run>>(/*macro_closure*/)", none),
            // The type of a closure parameter in a macro is not read.
            ("y.<<run>>(/*typed_closure*/)", none),
        ],
    );
}

/// An `impl` block of a trait says that its type implements the trait, and each of its methods
/// implements the method of the trait.
#[test]
fn an_impl_block_of_a_trait_gives_implementations() {
    let index = Index::of(&[
        (
            "src/lib.rs",
            "mod show;\nuse std::fmt;\nuse show::Show;\npub struct A;\nimpl A {\n    fn show(&self) {}\n}\nimpl Show for A {\n    fn show(&self) {}\n}\nimpl fmt::Display for A {\n    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) }\n}\npub struct W<T>(T);\nimpl<T> Show for W<T> {\n    fn show(&self) {}\n}\nimpl<T: Show> Missing for T {}\n",
        ),
        ("src/show.rs", "pub trait Show {\n    fn show(&self);\n}\n"),
    ]);
    let mut found: Vec<String> = Vec::new();
    for document in &index.scip.documents {
        for symbol in &document.symbols {
            for relation in &symbol.relationships {
                assert!(relation.is_implementation);
                let short = |s: &str| s.splitn(5, ' ').last().unwrap().to_owned();
                found.push(format!(
                    "{} -> {}",
                    short(&symbol.symbol),
                    short(&relation.symbol)
                ));
            }
        }
    }
    found.sort();
    assert_eq!(
        found,
        [
            "src/lib/A# -> src/show/Show#",
            "src/lib/A# -> std/fmt/Display.",
            "src/lib/W# -> src/show/Show#",
            "src/lib/`<A as Show>`#show(). -> src/show/Show#show().",
            "src/lib/`<W<T> as Show>`#show(). -> src/show/Show#show().",
        ]
    );
}
