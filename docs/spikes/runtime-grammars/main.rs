//! Grammar-loading spike: built-in crate vs wasm (wasmtime) vs dlopen'd .so.
//!
//! Usage:
//!   grammar-spike py <spec> <query.scm> <dir> <threads>
//!   grammar-spike md <block-spec> <inline-spec> <yaml-spec> <dir>
//! where <spec> is `builtin:<name>`, `wasm:<name>:<path>` or `so:<name>:<path>`.

use std::fs;
use std::path::{Path, PathBuf};
#[cfg(feature = "wasm")]
use std::sync::Mutex;
use std::time::Instant;

use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, Range, Tree};

struct Ctx {
    #[cfg(feature = "wasm")]
    engine: tree_sitter::wasmtime::Engine,
    #[cfg(feature = "wasm")]
    loader: Mutex<Option<tree_sitter::WasmStore>>,
}

impl Ctx {
    fn new() -> Self {
        #[cfg(feature = "wasm")]
        {
            let t = Instant::now();
            let engine = tree_sitter::wasmtime::Engine::default();
            let store = tree_sitter::WasmStore::new(&engine).expect("wasm store");
            eprintln!("wasm engine+store setup: {:.2} ms", ms(t));
            Self {
                engine,
                loader: Mutex::new(Some(store)),
            }
        }
        #[cfg(not(feature = "wasm"))]
        Self {}
    }

    /// A parser for this thread. With wasm, each parser owns its own store.
    fn parser(&self) -> Parser {
        #[allow(unused_mut)]
        let mut p = Parser::new();
        #[cfg(feature = "wasm")]
        {
            let store = tree_sitter::WasmStore::new(&self.engine).expect("wasm store");
            p.set_wasm_store(store).expect("set store");
        }
        p
    }

    fn load(&self, spec: &str) -> Language {
        let t = Instant::now();
        let mut parts = spec.splitn(3, ':');
        let kind = parts.next().unwrap();
        let name = parts.next().expect("name");
        let lang: Language = match kind {
            #[cfg(feature = "native")]
            "builtin" => match name {
                "python" => tree_sitter_python::LANGUAGE.into(),
                "markdown" => tree_sitter_md::LANGUAGE.into(),
                "markdown_inline" => tree_sitter_md::INLINE_LANGUAGE.into(),
                "yaml" => tree_sitter_yaml::LANGUAGE.into(),
                other => panic!("no builtin {other}"),
            },
            #[cfg(feature = "wasm")]
            "wasm" => {
                let path = parts.next().expect("path");
                let bytes = fs::read(path).expect("read wasm");
                let mut guard = self.loader.lock().unwrap();
                let store = guard.as_mut().unwrap();
                match store.load_language(name, &bytes) {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("LOAD ERROR {spec}: {e}");
                        std::process::exit(3)
                    }
                }
            }
            #[cfg(feature = "dylib")]
            "so" => {
                let path = parts.next().expect("path");
                unsafe {
                    let lib = libloading::Library::new(path).expect("dlopen");
                    let sym: libloading::Symbol<unsafe extern "C" fn() -> *const ()> = lib
                        .get(format!("tree_sitter_{name}").as_bytes())
                        .expect("symbol");
                    let f = *sym;
                    std::mem::forget(lib); // a Language must never outlive its code
                    Language::new(tree_sitter_language::LanguageFn::from_raw(f))
                }
            }
            other => panic!("spec kind {other} not compiled in"),
        };
        let abi = lang.abi_version();
        eprintln!(
            "load {spec}: {:.2} ms, abi {abi} (runtime accepts {}..={}), name {:?}, is_wasm {}",
            ms(t),
            tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
            tree_sitter::LANGUAGE_VERSION,
            lang.name(),
            is_wasm(&lang),
        );
        lang
    }
}

#[cfg(feature = "wasm")]
fn is_wasm(l: &Language) -> bool {
    l.is_wasm()
}
#[cfg(not(feature = "wasm"))]
fn is_wasm(_: &Language) -> bool {
    false
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn files(dir: &Path, ext: &str, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| e.expect("entry").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            files(&p, ext, out);
        } else if p.extension().is_some_and(|e| e == ext) {
            let bytes = fs::read(&p).expect("read");
            out.push((p, bytes));
        }
    }
}

fn peak_rss_kb() -> String {
    let s = fs::read_to_string("/proc/self/status").expect("status");
    s.lines()
        .find(|l| l.starts_with("VmHWM"))
        .unwrap_or("VmHWM: ?")
        .to_string()
}

fn py(ctx: &Ctx, spec: &str, query_path: &str, dir: &str, threads: usize) {
    let lang = ctx.load(spec);
    let mut src = Vec::new();
    files(Path::new(dir), "py", &mut src);
    let total: usize = src.iter().map(|f| f.1.len()).sum();
    eprintln!("corpus: {} files, {} bytes", src.len(), total);

    let mut parser = ctx.parser();
    parser.set_language(&lang).expect("set_language");
    let t = Instant::now();
    let first = parser.parse(&src[0].1, None).expect("parse");
    eprintln!("first parse (incl. store instantiation): {:.2} ms", ms(t));
    drop(first);

    let t = Instant::now();
    let trees: Vec<Tree> = src
        .iter()
        .map(|f| parser.parse(&f.1, None).expect("parse"))
        .collect();
    let secs = t.elapsed().as_secs_f64();
    let nodes: usize = trees.iter().map(|t| t.root_node().descendant_count()).sum();
    let errs = trees.iter().filter(|t| t.root_node().has_error()).count();
    eprintln!(
        "parse 1 thread: {:.1} ms, {:.2} MB/s, {:.0} files/s, nodes {nodes}, trees with errors {errs}",
        secs * 1000.0,
        total as f64 / secs / 1e6,
        src.len() as f64 / secs
    );

    let qtext = fs::read_to_string(query_path).expect("query file");
    let t = Instant::now();
    let query = match Query::new(&lang, &qtext) {
        Ok(q) => q,
        Err(e) => {
            eprintln!("QUERY ERROR {query_path}: {e}");
            std::process::exit(4)
        }
    };
    eprintln!(
        "query compile: {:.2} ms, {} patterns, {} captures",
        ms(t),
        query.pattern_count(),
        query.capture_names().len()
    );
    let t = Instant::now();
    let mut matches = 0usize;
    let mut caps = 0usize;
    let mut cursor = QueryCursor::new();
    for (tree, f) in trees.iter().zip(&src) {
        let mut it = cursor.matches(&query, tree.root_node(), f.1.as_slice());
        while let Some(m) = it.next() {
            matches += 1;
            caps += m.captures().len();
        }
    }
    eprintln!("query run: {:.1} ms, {matches} matches, {caps} captures", ms(t));
    drop(trees);

    // Several threads share one Language; each thread makes its own parser (and store).
    let chunk = src.len().div_ceil(threads);
    let t = Instant::now();
    let per: Vec<usize> = std::thread::scope(|s| {
        let hs: Vec<_> = src
            .chunks(chunk)
            .map(|part| {
                let lang = lang.clone();
                s.spawn(move || {
                    let mut p = ctx.parser();
                    p.set_language(&lang).expect("set_language");
                    part.iter()
                        .map(|f| p.parse(&f.1, None).unwrap().root_node().descendant_count())
                        .sum::<usize>()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("thread")).collect()
    });
    let secs = t.elapsed().as_secs_f64();
    let n2: usize = per.iter().sum();
    eprintln!(
        "parse {threads} threads: {:.1} ms, {:.2} MB/s, nodes {n2} (same as 1 thread: {})",
        secs * 1000.0,
        total as f64 / secs / 1e6,
        n2 == nodes
    );
    eprintln!("{}", peak_rss_kb());
}

fn walk<'a>(n: Node<'a>, f: &mut impl FnMut(Node<'a>)) {
    f(n);
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        walk(ch, f);
    }
}

fn md(ctx: &Ctx, b: &str, i: &str, y: &str, dir: &str) {
    let (lb, li, ly) = (ctx.load(b), ctx.load(i), ctx.load(y));
    let mut src = Vec::new();
    files(Path::new(dir), "md", &mut src);
    let total: usize = src.iter().map(|f| f.1.len()).sum();
    eprintln!("corpus: {} files, {} bytes", src.len(), total);
    let (mut pb, mut pi, mut py) = (ctx.parser(), ctx.parser(), ctx.parser());
    pb.set_language(&lb).unwrap();
    pi.set_language(&li).unwrap();
    py.set_language(&ly).unwrap();
    let (mut inl, mut inl_nodes, mut inl_err, mut ym, mut ym_nodes, mut ym_err, mut blk_err) =
        (0, 0, 0, 0, 0, 0, 0);
    let mut sample = String::new();
    let t = Instant::now();
    for f in &src {
        let tree = pb.parse(&f.1, None).unwrap();
        if tree.root_node().has_error() {
            blk_err += 1;
        }
        let mut inline_ranges: Vec<Range> = Vec::new();
        let mut yaml_ranges: Vec<Range> = Vec::new();
        walk(tree.root_node(), &mut |n| match n.kind() {
            "inline" => inline_ranges.push(n.range()),
            "minus_metadata" => yaml_ranges.push(n.range()),
            _ => {}
        });
        for r in inline_ranges {
            pi.set_included_ranges(&[r]).unwrap();
            let t2 = pi.parse(&f.1, None).unwrap();
            inl += 1;
            inl_nodes += t2.root_node().descendant_count();
            if t2.root_node().has_error() {
                inl_err += 1;
            }
        }
        for r in yaml_ranges {
            py.set_included_ranges(&[r]).unwrap();
            let t2 = py.parse(&f.1, None).unwrap();
            ym += 1;
            ym_nodes += t2.root_node().descendant_count();
            if t2.root_node().has_error() {
                ym_err += 1;
            }
            if sample.is_empty() {
                sample = t2.root_node().to_sexp().chars().take(160).collect();
            }
        }
    }
    let secs = t.elapsed().as_secs_f64();
    eprintln!(
        "md: {:.1} ms ({:.2} MB/s); block errors {blk_err}; inline parses {inl} nodes {inl_nodes} errors {inl_err}; yaml front matter {ym} nodes {ym_nodes} errors {ym_err}",
        secs * 1000.0,
        total as f64 / secs / 1e6
    );
    eprintln!("yaml sample: {sample}");
    eprintln!("{}", peak_rss_kb());
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let ctx = Ctx::new();
    match a.get(1).map(String::as_str) {
        Some("py") => py(&ctx, &a[2], &a[3], &a[4], a[5].parse().unwrap()),
        Some("md") => md(&ctx, &a[2], &a[3], &a[4], &a[5]),
        Some("load") => {
            for spec in &a[2..] {
                let l = ctx.load(spec);
                let mut p = ctx.parser();
                match p.set_language(&l) {
                    Ok(()) => eprintln!("  set_language ok; parse of empty text: {:?}", p.parse("", None).map(|t| t.root_node().kind().to_string())),
                    Err(e) => eprintln!("  set_language FAILED: {e}"),
                }
            }
        }
        _ => {
            eprintln!("usage: see source");
            std::process::exit(2)
        }
    }
}
