//! Write the declarations and the reference outcomes of a project as two tables.
//!
//!     cargo run --release --example facts -- --pack DIR --root DIR --out PREFIX
//!
//! `PREFIX.defs.tsv` has one row for each declaration, and `PREFIX.refs.tsv` has one row for
//! each reference. Columns are in UTF-16 code units, as the comparer of the measurements reads
//! them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use scippy_engine::{
    Grammar, Grammars, Inventory, LinkedFacts, Outcome, Pack, PackSource, RawFile, Span, Target,
};
use scippy_model::ProjectRelativePath;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let get = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .ok_or_else(|| format!("missing {key}"))
    };
    let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
    let pack = Arc::new(Pack::load(
        &PackSource::read_dir(Path::new(get("--pack")?))?,
        &grammars,
    )?);
    let root = PathBuf::from(get("--root")?);
    let mut raw = Vec::new();
    walk(&root, &root, &pack, &mut raw)?;
    let inventory = Inventory::new(pack, raw)?;
    let linked = LinkedFacts::link(inventory.parse()?);
    write_tables(&linked, Path::new(get("--out")?))?;
    for loss in linked.losses() {
        eprintln!("loss {:?}", loss);
    }
    Ok(())
}

fn walk(dir: &Path, root: &Path, pack: &Pack, out: &mut Vec<RawFile>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if !pack.skips_dir(&name) {
                walk(&path, root, pack, out)?;
            }
        } else if kind.is_file() {
            let relative = path.strip_prefix(root).map_err(std::io::Error::other)?;
            let text = relative.to_string_lossy().replace('\\', "/");
            let Ok(path_id) = ProjectRelativePath::new(&text) else {
                continue;
            };
            if pack.claims(&path_id).is_some() {
                out.push(RawFile {
                    path: path_id,
                    bytes: std::fs::read(&path)?,
                });
            }
        }
    }
    Ok(())
}

/// Line and UTF-16 column of a byte offset.
struct Lines<'t> {
    text: &'t str,
    starts: Vec<usize>,
}

impl<'t> Lines<'t> {
    fn new(text: &'t str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { text, starts }
    }

    fn at(&self, byte: u32) -> (usize, usize) {
        let line = self.starts.partition_point(|s| *s <= byte as usize) - 1;
        let col = self.text[self.starts[line]..byte as usize]
            .chars()
            .map(char::len_utf16)
            .sum();
        (line, col)
    }
}

fn write_tables(linked: &LinkedFacts<'_>, prefix: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let inventory = linked.inventory();
    let mut defs =
        std::io::BufWriter::new(std::fs::File::create(prefix.with_extension("defs.tsv"))?);
    let mut refs =
        std::io::BufWriter::new(std::fs::File::create(prefix.with_extension("refs.tsv"))?);
    let all_lines: std::collections::HashMap<_, _> = inventory
        .ids()
        .map(|id| (id, Lines::new(linked.file(id).text())))
        .collect();
    let site = |id: scippy_engine::DefId, span: Span| {
        let (line, col) = all_lines[&id.file()].at(span.start);
        format!("{}:{line}:{col}", inventory.file(id.file()).path())
    };
    for id in inventory.ids() {
        let path = inventory.file(id).path();
        let lines = &all_lines[&id];
        for decl in linked.declarations(id) {
            let (line, col) = lines.at(decl.name_span.start);
            let digests = decl.digests.map_or(String::new(), |d| {
                format!("{}\t{}\t{}", d.sig, d.body, d.body_tokens)
            });
            writeln!(
                defs,
                "{path}\t{line}\t{col}\t{}\t{}\t{}\t{}\t{}\t{}",
                decl.name,
                decl.kind.code(),
                decl.body.is_some(),
                decl.summary.start,
                decl.summary.end,
                digests
            )?;
        }
        for one in linked.references(id) {
            let reference = linked.site(id, one);
            let (line, col) = lines.at(reference.span.start);
            let (kind, targets, reason) = match one.outcome() {
                Outcome::Resolved(Target::Entity(e)) => {
                    ("defs", sites(linked, e.sites(), &site), String::new())
                }
                Outcome::Resolved(Target::Module(file)) => (
                    "module",
                    inventory.file(*file).path().to_string(),
                    String::new(),
                ),
                Outcome::Resolved(Target::Outside(o)) => {
                    let name = o.name().map_or(String::new(), |n| format!(":{n}"));
                    (
                        "outside",
                        format!("{}{name}", o.path().join(".")),
                        String::new(),
                    )
                }
                Outcome::Resolved(Target::Builtin(_)) => ("builtin", String::new(), String::new()),
                Outcome::Resolved(Target::BuiltinMember { class, .. }) => {
                    ("builtin", class.clone(), String::new())
                }
                Outcome::Ambiguous(c) => {
                    let all: Vec<_> = c.iter().flat_map(|e| e.sites().iter().copied()).collect();
                    ("ambiguous", sites(linked, &all, &site), String::new())
                }
                Outcome::Unresolved(reason) => {
                    ("unresolved", String::new(), reason.code().to_owned())
                }
            };
            let route = one.route().map_or("-", |r| r.code());
            writeln!(
                refs,
                "{path}\t{line}\t{col}\t{}\t{kind}\t{route}\t{targets}\t{reason}",
                reference.text
            )?;
        }
    }
    defs.flush()?;
    refs.flush()
}

fn sites(
    linked: &LinkedFacts<'_>,
    ids: &[scippy_engine::DefId],
    site: &impl Fn(scippy_engine::DefId, Span) -> String,
) -> String {
    let named = ids
        .iter()
        .filter_map(|id| linked.declaration(*id).map(|d| site(*id, d.name_span)));
    named.collect::<Vec<_>>().join(";")
}
