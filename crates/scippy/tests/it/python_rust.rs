//! Links from Python to the Rust code behind a native module: one test for each rule.

use crate::rust_links::{Index, check};

const CARGO: (&str, &str) = (
    "Cargo.toml",
    "[package]\nname = \"pkg-native\"\nversion = \"0.1.0\"\n\n[lib]\nname = \"_mod\"\n",
);
const MATURIN: (&str, &str) = (
    "pyproject.toml",
    "[tool.maturin]\nmodule-name = \"pkg._mod\"\npython-source = \"python\"\n",
);
const PRELUDE: &str = "use pyo3::prelude::*;\n";

/// A maturin project with the package `pkg`, the module `pkg._mod` from `lib`, and `code` as the
/// one Python file that uses it.
fn project(lib: &str, code: &str) -> Index {
    with(&[], lib, code)
}

/// `path:line` of the first line of `lib` that starts `needle`.
fn line_of(lib: &str, needle: &str) -> String {
    let text = format!("{PRELUDE}{lib}");
    let at = text.find(needle).expect("the needle is in the code");
    format!("src/lib.rs:{}", text[..at].matches('\n').count() + 1)
}

fn with(more: &[(&str, &str)], lib: &str, code: &str) -> Index {
    let lib = format!("{PRELUDE}{lib}");
    let mut files = vec![
        CARGO,
        MATURIN,
        ("src/lib.rs", lib.as_str()),
        ("python/pkg/__init__.py", ""),
        ("python/pkg/use.py", code),
    ];
    files.retain(|(path, _)| more.iter().all(|(other, _)| other != path));
    files.extend_from_slice(more);
    Index::of(&files)
}

const USE: &str = "python/pkg/use.py";

/// A class and a function in a module of the function form.
const PLAIN: &str = r#"
#[pyclass]
pub struct Thing;

#[pyfunction]
fn make() -> PyResult<Thing> { todo!() }

#[pymodule]
fn _mod(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Thing>()?;
    m.add_function(wrap_pyfunction!(make, m)?)?;
    Ok(())
}
"#;
const PLAIN_USE: &str = "from pkg import _mod\nfrom pkg._mod import Thing, make\n";

fn plain_links(index: &Index, path: &str) {
    check(
        index,
        path,
        &[
            ("import <<_mod>>\n", "src/lib.rs:10"),
            ("import <<Thing>>, make", "src/lib.rs:4"),
            ("Thing, <<make>>", "src/lib.rs:7"),
        ],
    );
}

fn no_links(index: &Index) {
    check(
        index,
        USE,
        &[
            ("import <<Thing>>, make", "none"),
            ("Thing, <<make>>", "none"),
        ],
    );
}

#[test]
fn maturin_names_the_module() {
    plain_links(&project(PLAIN, PLAIN_USE), USE);
}

#[test]
fn the_library_name_is_the_module_name_when_maturin_writes_none() {
    // `pyo3` classes that write a module of their own change only `__module__`.
    let lib = PLAIN.replace("#[pyclass]", "#[pyclass(module = \"other\")]");
    let index = Index::of(&[
        CARGO,
        (
            "pyproject.toml",
            "[build-system]\nbuild-backend = \"maturin\"\n",
        ),
        ("src/lib.rs", &format!("{PRELUDE}{lib}")),
        ("use.py", "from _mod import Thing\n"),
    ]);
    check(&index, "use.py", &[("import <<Thing>>", "src/lib.rs:4")]);
}

#[test]
fn setuptools_rust_names_the_module_in_toml_and_in_setup_py() {
    let toml =
        "[[tool.setuptools-rust.ext-modules]]\ntarget = \"pkg._mod\"\npath = \"rust/Cargo.toml\"\n";
    let setup = [
        "from setuptools_rust import RustExtension\nsetup(rust_extensions=[RustExtension(\"pkg._mod\", \"rust/Cargo.toml\")])\n",
        "setup(rust_extensions=[RustExtension(\"pkg._mod\", path=\"rust/Cargo.toml\")])\n",
        "setup(rust_extensions=[RustExtension(target=\"pkg._mod\", path=\"rust/Cargo.toml\")])\n",
    ];
    let mut cases = vec![("pyproject.toml", toml)];
    cases.extend(setup.map(|text| ("setup.py", text)));
    for manifest in cases {
        println!("{manifest:?}");
        let index = Index::of(&[
            ("rust/Cargo.toml", CARGO.1),
            ("rust/src/lib.rs", &format!("{PRELUDE}{PLAIN}")),
            manifest,
            ("pkg/__init__.py", ""),
            ("pkg/use.py", PLAIN_USE),
        ]);
        check(
            &index,
            "pkg/use.py",
            &[("import <<Thing>>, make", "rust/src/lib.rs:4")],
        );
    }
}

#[test]
fn a_name_that_the_code_does_not_give_the_module_links_nothing() {
    // No `#[pymodule]` has the last part of the name.
    let lib = PLAIN.replace("fn _mod(", "fn other(");
    no_links(&project(&lib, PLAIN_USE));
    // Two have it.
    let twice = format!("{PLAIN}\nmod b {{\n    #[pymodule]\n    fn _mod() {{}}\n}}\n");
    no_links(&project(&twice, PLAIN_USE));
    // A module that a source file of the project is.
    let index = with(&[("python/pkg/_mod.py", "Thing = 1\n")], PLAIN, PLAIN_USE);
    check(
        &index,
        USE,
        &[("import <<Thing>>, make", "python/pkg/_mod.py:1")],
    );
    // Two builds of two crates give one name.
    let other = ("other/Cargo.toml", CARGO.1);
    let setup = (
        "setup.py",
        "setup(rust_extensions=[RustExtension(\"pkg._mod\", \"other/Cargo.toml\")])\n",
    );
    no_links(&with(&[other, setup], PLAIN, PLAIN_USE));
}

#[test]
fn the_package_of_the_module_is_one_folder() {
    let code = ("a/pkg/__init__.py", "from pkg._mod import Thing\n");
    let manifest = (
        "pyproject.toml",
        "[tool.maturin]\nmodule-name = \"pkg._mod\"\n",
    );
    let lib = format!("{PRELUDE}{PLAIN}");
    let one = Index::of(&[CARGO, manifest, ("src/lib.rs", &lib), code]);
    check(&one, code.0, &[("import <<Thing>>", "src/lib.rs:4")]);
    let two = Index::of(&[
        CARGO,
        manifest,
        ("src/lib.rs", &lib),
        code,
        ("b/pkg/__init__.py", ""),
    ]);
    check(&two, code.0, &[("import <<Thing>>", "none")]);
}

const CLASSES: &str = r#"
#[pyclass(subclass)]
pub struct Base {
    #[pyo3(get, set)]
    size: usize,
    hidden: usize,
}

#[pymethods]
impl Base {
    #[new]
    fn new() -> Self { todo!() }
    fn run(&self) {}
    #[getter]
    fn get_name(&self) -> String { todo!() }
    #[setter]
    fn set_name(&mut self, name: String) {}
    #[getter(other_name)]
    fn read(&self) -> usize { 0 }
    #[staticmethod]
    fn load() -> PyResult<Self> { todo!() }
    #[classmethod]
    fn open(cls: &Bound<'_, PyType>) -> Option<Py<Base>> { todo!() }
    #[classattr]
    fn zero() -> Self { todo!() }
    #[classattr]
    const LIMIT: usize = 3;
    fn child(&self) -> PyResult<Vec<Child>> { todo!() }
}

#[pyclass(extends = Base, get_all)]
pub struct Child {
    base: Option<Py<Base>>,
}

#[pyclass(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Color {
    DarkRed,
}

#[pymethods]
impl Color {
    fn show(&self) {}
}

#[pyclass(name = "Renamed")]
pub struct Original;

#[pymethods]
#[pyo3(rename_all = "camelCase")]
impl Original {
    fn long_name(&self) {}
    #[pyo3(name = "given")]
    fn code_name(&self) {}
}

#[pymodule]
fn _mod(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Base>()?;
    m.add_class::<Child>()?;
    m.add_class::<Color>()?;
    m.add_class::<Original>()?;
    Ok(())
}
"#;

#[test]
fn a_class_holds_what_its_methods_and_fields_say() {
    let code = "from pkg._mod import Base, Child, Color, Renamed\n\
        Base().run()\n\
        Base().size\n\
        Base().hidden\n\
        Base().name\n\
        Base().other_name\n\
        Base.load().run( )\n\
        Base.open().run(  )\n\
        Base.zero.run(   )\n\
        Base.LIMIT\n\
        for one in Base().child():\n    one.run(    )\n\
        Child().base.run(     )\n\
        Color.DARK_RED.show()\n\
        Renamed().longName()\n\
        Renamed().given()\n";
    let index = project(CLASSES, code);
    let line = |needle: &str| line_of(CLASSES, needle);
    check(
        &index,
        USE,
        &[
            ("Base().<<run>>()\n", &line("fn run(&self)")),
            ("Base().<<size>>", &line("size: usize,")),
            ("Base().<<hidden>>", "none"),
            ("Base().<<name>>", &line("fn get_name")),
            ("Base().<<other_name>>", &line("fn read(")),
            ("load().<<run>>( )", &line("fn run(&self)")),
            ("open().<<run>>(  )", &line("fn run(&self)")),
            ("zero.<<run>>(   )", &line("fn run(&self)")),
            ("Base.<<LIMIT>>", &line("const LIMIT")),
            ("one.<<run>>(    )", &line("fn run(&self)")),
            ("base.<<run>>(     )", &line("fn run(&self)")),
            ("Color.<<DARK_RED>>", &line("DarkRed,")),
            ("DARK_RED.<<show>>", &line("fn show(")),
            ("Renamed().<<longName>>", &line("fn long_name")),
            ("Renamed().<<given>>", &line("fn code_name")),
        ],
    );
}

#[test]
fn a_python_class_can_derive_from_a_native_one() {
    let code =
        "from pkg._mod import Base\n\nclass Mine(Base):\n    def go(self):\n        self.run()\n";
    let index = project(CLASSES, code);
    check(&index, USE, &[("self.<<run>>()", "src/lib.rs:14")]);
}

const FORMS: &str = r#"
mod errors;

#[pyfunction]
fn f() {}

#[pyfunction]
fn lonely() {}

#[pyclass]
pub struct Unregistered;

#[pymodule]
fn _mod(py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("Boom", py.get_type::<errors::Boom>())?;
    errors::register(m)?;
    Ok(())
}
"#;
const ERRORS: &str = r#"use pyo3::create_exception;
create_exception!(_mod, Boom, pyo3::exceptions::PyException);

pub fn register(parent: &Bound<'_, PyModule>) -> PyResult<()> {
    let child = PyModule::new(parent.py(), "child")?;
    child.add_function(wrap_pyfunction!(crate::f, &child)?)?;
    parent.add_submodule(&child)?;
    Ok(())
}
"#;

#[test]
fn registrations_in_helpers_submodules_and_exceptions_are_read() {
    let code =
        "from pkg import _mod\nfrom pkg._mod import Boom, Unregistered, lonely\n_mod.child.f()\n";
    let index = with(&[("src/errors.rs", ERRORS)], FORMS, code);
    check(
        &index,
        USE,
        &[
            ("import <<Boom>>", "src/errors.rs:2"),
            ("<<Unregistered>>, lonely", "none"),
            ("Unregistered, <<lonely>>", "none"),
            ("child.<<f>>()", "src/lib.rs:6"),
        ],
    );
}

const BLOCK: &str = r#"
mod other;

#[pymodule]
mod _mod {
    use pyo3::prelude::*;

    #[pymodule_export]
    use crate::other::{Listed, listed as not_this_name};

    #[pymodule_export]
    const LIMIT: usize = 1;

    #[pyfunction]
    fn inline() {}

    #[pymodule]
    mod sub {
        #[pymodule_export]
        use crate::other::deeper;
    }

    #[pymodule_init]
    fn init(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add_class::<crate::other::Late>()
    }
}
"#;
const OTHER: &str = r#"use pyo3::prelude::*;

#[pyclass]
pub struct Listed;

#[pyfunction]
pub fn listed() {}

#[pyfunction]
pub fn deeper() {}

#[pyclass]
pub struct Late;
"#;

#[test]
fn a_mod_block_holds_its_exports_its_items_and_what_init_adds() {
    let code = "from pkg import _mod\nfrom pkg._mod import Listed, listed, LIMIT, inline, Late\n_mod.sub.deeper()\n";
    let index = with(&[("src/other.rs", OTHER)], BLOCK, code);
    check(
        &index,
        USE,
        &[
            ("import <<Listed>>", "src/other.rs:4"),
            ("Listed, <<listed>>", "src/other.rs:7"),
            ("<<LIMIT>>, inline", "src/lib.rs:13"),
            ("<<inline>>, Late", "src/lib.rs:16"),
            ("inline, <<Late>>", "src/other.rs:13"),
            ("sub.<<deeper>>", "src/other.rs:10"),
        ],
    );
}

/// What a build decides, what a macro makes, and what runs only sometimes.
const UNCERTAIN: &str = r#"
#[pyclass(subclass)]
pub struct Base;

#[pymethods]
impl Base {
    fn a(&self) {}
    fn b(&self) {}
    fn c(&self) {}
}

#[pyclass(extends = Base)]
pub struct Guarded {
    #[cfg(unix)]
    #[pyo3(get)]
    size: usize,
}

#[pymethods]
impl Guarded {
    #[cfg(unix)]
    fn a(&self) {}
    fn b(&self) {}
}

#[pyclass(extends = Base)]
pub struct Generated;

#[pymethods]
impl Generated {
    make_methods!();
    fn b(&self) {}
}

#[pyclass(extends = PyException)]
pub struct Foreign;

#[pymethods]
impl Foreign {
    fn b(&self) {}
}

#[cfg_attr(feature = "python", pyclass)]
pub struct Feature;

#[cfg_attr(feature = "x", derive(Debug))]
#[pyclass]
pub struct Derived;

#[pyclass]
pub struct Maybe;
#[pyclass]
pub struct Looped;
#[pyclass]
pub struct First;
#[pyclass(name = "First")]
pub struct Second;

#[pymodule]
fn _mod(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Base>()?;
    m.add_class::<Guarded>()?;
    m.add_class::<Generated>()?;
    m.add_class::<Foreign>()?;
    m.add_class::<Feature>()?;
    m.add_class::<Derived>()?;
    if cfg!(unix) {
        m.add_class::<Maybe>()?;
    }
    for _ in 0..1 {
        m.add_class::<Looped>()?;
    }
    m.add_class::<First>()?;
    m.add_class::<Second>()?;
    m.add("Value", 1)?;
    Ok(())
}
"#;

#[test]
fn what_is_not_certain_links_nothing_and_hides_the_base() {
    let code = "from pkg._mod import Guarded, Generated, Foreign, Feature, Derived, Maybe, Looped, First, Value\n\
        Guarded().a()\n\
        Guarded().b()\n\
        Guarded().c()\n\
        Guarded().size\n\
        Generated().a( )\n\
        Generated().b( )\n\
        Foreign().a(  )\n\
        Foreign().b(  )\n";
    let index = project(UNCERTAIN, code);
    let line = |needle: &str| line_of(UNCERTAIN, needle);
    check(
        &index,
        USE,
        &[
            // Without the method under `cfg`, Python finds the one of the base.
            ("Guarded().<<a>>()", "none"),
            (
                "Guarded().<<b>>()",
                &line("fn b(&self) {}\n}\n\n#[pyclass(extends = Base)]"),
            ),
            ("Guarded().<<c>>()", &line("fn c(&self)")),
            // The field is the only one of its name.
            ("Guarded().<<size>>", &line("size: usize,")),
            // A macro can add a method, and so can a base outside the project.
            ("Generated().<<a>>( )", "none"),
            ("Foreign().<<a>>(  )", "none"),
            ("<<Feature>>, Derived", &line("pub struct Feature")),
            ("<<Derived>>, Maybe", &line("pub struct Derived")),
            ("<<Maybe>>, Looped", "none"),
            ("<<Looped>>, First", "none"),
            ("<<First>>, Value", "none"),
            ("First, <<Value>>", "none"),
        ],
    );
}

/// Items and registrations that only some builds have.
const SOMETIMES: &str = r#"
#[cfg(unix)]
#[pyfunction]
fn ping() {}

#[cfg(unix)]
#[pyfunction]
fn twice() {}
#[cfg(windows)]
#[pyfunction(name = "twice")]
fn again() {}

#[pyfunction]
fn len() {}

#[pyclass]
pub struct Late;

#[cfg_attr(feature = "python", pyclass)]
pub struct Thing;

#[cfg_attr(feature = "python", pymethods)]
impl Thing {
    fn go(&self) {}
}

#[pymodule]
fn _mod(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(ping, m)?)?;
    m.add_function(wrap_pyfunction!(twice, m)?)?;
    m.add_function(wrap_pyfunction!(again, m)?)?;
    #[cfg(unix)]
    m.add_function(wrap_pyfunction!(len, m)?)?;
    #[cfg(unix)]
    m.add_class::<Late>()?;
    m.add_class::<Thing>()?;
    Ok(())
}
"#;

#[test]
fn an_item_of_some_builds_is_linked_when_it_is_the_only_candidate() {
    let code = "from pkg._mod import ping, twice, Late, Thing\nThing().go()\n";
    let index = project(SOMETIMES, code);
    let line = |needle: &str| line_of(SOMETIMES, needle);
    check(
        &index,
        USE,
        &[
            ("import <<ping>>, twice", &line("fn ping")),
            ("<<twice>>, Late", "none"),
            ("<<Late>>, Thing", &line("pub struct Late")),
            ("Late, <<Thing>>", &line("pub struct Thing")),
            ("Thing().<<go>>", &line("fn go")),
        ],
    );
}

#[test]
fn for_a_star_import_a_name_of_some_builds_can_be_missing() {
    let helpers = ("python/pkg/plain.py", "def ping():\n    pass\n");
    let links = |more: (&str, &str), code: &str, needle: &str, target: &str| {
        let index = with(&[helpers, more], SOMETIMES, code);
        check(&index, USE, &[(needle, target)]);
    };
    let empty = ("python/pkg/other.py", "");
    let ping = line_of(SOMETIMES, "fn ping");
    // The only source of the name.
    links(
        empty,
        "from pkg._mod import *\nping()\n",
        "<<ping>>()\n",
        &ping,
    );
    // An earlier star, a definition before the star, and a built-in.
    let two = "from pkg.plain import *\nfrom pkg._mod import *\nping()\n";
    links(empty, two, "<<ping>>()\n", "none");
    let own = "def ping():\n    pass\nfrom pkg._mod import *\nping()\n";
    links(empty, own, "<<ping>>()\n", "none");
    links(
        empty,
        "from pkg._mod import *\nlen([])\n",
        "<<len>>(",
        "none",
    );
    // The same through another module, by a star and by name.
    let agg = (
        "python/pkg/other.py",
        "from pkg.plain import *\nfrom pkg._mod import *\n",
    );
    links(
        agg,
        "from pkg.other import *\nping()\n",
        "<<ping>>()\n",
        "none",
    );
    links(
        agg,
        "from pkg.other import ping\n",
        "import <<ping>>",
        "none",
    );
    // A later star that is sure to have the name wins, as always.
    let later = "from pkg._mod import *\nfrom pkg.plain import *\nping()\n";
    links(empty, later, "<<ping>>()\n", "python/pkg/plain.py:1");
}

#[test]
fn an_earlier_source_is_not_certain_after_a_star_of_a_partly_known_module() {
    let lib = PLAIN.replace("Ok(())", "register_all!(m);\n    Ok(())");
    let helpers = ("python/pkg/plain.py", "def ping():\n    pass\n");
    for code in [
        "from pkg.plain import *\nfrom pkg._mod import *\nping()\n",
        "from pkg.plain import ping\nfrom pkg._mod import *\nping()\n",
        "def ping():\n    pass\nfrom pkg._mod import *\nping()\n",
    ] {
        check(
            &with(&[helpers], &lib, code),
            USE,
            &[("<<ping>>()\n", "none")],
        );
    }
}

#[test]
fn a_module_with_a_registration_that_is_not_read_gives_no_other_meaning() {
    // The macro can register `helper`, and the later star then replaces the Python one.
    let lib = PLAIN.replace("Ok(())", "register_all!(m);\n    Ok(())");
    let more = [
        ("python/pkg/plain.py", "def helper():\n    pass\n"),
        (
            "python/pkg/__init__.py",
            "from pkg.plain import *\nfrom pkg._mod import *\n",
        ),
    ];
    let code = "from pkg import helper, make\nfrom pkg._mod import missing\n\
        from pkg.plain import *\nfrom pkg._mod import *\nhelper()\n";
    let index = with(&more, &lib, code);
    check(
        &index,
        USE,
        &[
            ("import <<helper>>, make", "none"),
            ("helper, <<make>>", "src/lib.rs:7"),
            ("import <<missing>>", "none"),
            ("<<helper>>()", "none"),
        ],
    );
    // With every registration read, the name is the Python one.
    let index = with(&more, PLAIN, code);
    check(
        &index,
        USE,
        &[("import <<helper>>, make", "python/pkg/plain.py:1")],
    );
}

#[test]
fn a_change_of_rust_alone_changes_the_links_of_python() {
    let index = project(PLAIN, PLAIN_USE);
    plain_links(&index, USE);
    let lib = PLAIN.replace("    m.add_class::<Thing>()?;\n", "");
    check(
        &project(&lib, PLAIN_USE),
        USE,
        &[("import <<Thing>>, make", "none")],
    );
}

#[test]
fn a_project_without_a_native_module_is_not_read_for_exports() {
    // The same code with no manifest that builds a module.
    let index = Index::of(&[
        CARGO,
        ("src/lib.rs", &format!("{PRELUDE}{PLAIN}")),
        ("python/pkg/__init__.py", ""),
        (USE, PLAIN_USE),
    ]);
    no_links(&index);
}

const FORMS_OF_EXPORT: &str = r#"
mod other;
mod api {
    pub use crate::other::{deeper as shared, listed};
}

macro_rules! add_class {
    ($name:ident) => {
        #[pyclass]
        pub struct $name;
    };
}

#[pyclass]
pub enum Mode {
    #[pyo3(name = "FAST")]
    Fast,
}

#[pyfunction]
fn f() {}

#[pymodule]
mod _mod {
    #[pymodule_export]
    use crate::api::{listed, shared};
    #[pymodule_export]
    use crate::Mode;

    add_class!(Made);

    #[pymodule_init]
    fn init(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add("alias", wrap_pyfunction!(crate::f, m)?)?;
        m.add("VERSION", 1)?;
        m.add_submodule(&crate::other::create_module(m.py())?)?;
        Ok(())
    }
}
"#;

#[test]
fn each_form_of_export_is_read() {
    let code = "from pkg import _mod\nfrom pkg._mod import listed, deeper, Mode, alias, VERSION, Made\nMode.FAST\n";
    let index = with(&[("src/other.rs", OTHER)], FORMS_OF_EXPORT, code);
    let line = |needle: &str| line_of(FORMS_OF_EXPORT, needle);
    check(
        &index,
        USE,
        &[
            ("import <<listed>>", "src/other.rs:7"),
            ("<<deeper>>, Mode", "src/other.rs:10"),
            ("<<Mode>>, alias", &line("pub enum Mode")),
            ("<<alias>>, VERSION", &line("fn f() {}")),
            ("<<VERSION>>, Made", "none"),
            ("VERSION, <<Made>>", "none"),
            ("Mode.<<FAST>>", &line("Fast,")),
        ],
    );
}

const ALIASES: &str = r#"
mod types;
use types::{PyRes, Swapped};

#[pyclass]
pub struct Thing;

#[pymethods]
impl Thing {
    #[new]
    fn new() -> Self { todo!() }
    fn run(&self) {}
    fn one(&self) -> PyRes<Thing> { todo!() }
    fn two(&self) -> Swapped<PyErr, Thing> { todo!() }
}

#[pymodule]
fn _mod(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Thing>()
}
"#;

#[test]
fn a_result_type_can_be_written_with_an_alias() {
    let code = "from pkg._mod import Thing\nThing().one().run()\nThing().two().run( )\n";
    // The file of the aliases has no star import that could bring a `Result`.
    let types = "use pyo3::{Py, PyErr};\n\
        pub type PyRes<T> = Result<T, PyErr>;\n\
        pub type Swapped<E, T> = Result<T, E>;\n";
    let index = with(&[("src/types.rs", types)], ALIASES, code);
    let run = line_of(ALIASES, "fn run");
    check(
        &index,
        USE,
        &[("one().<<run>>()", &run), ("two().<<run>>( )", &run)],
    );
}
