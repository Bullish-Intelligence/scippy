//! `scippy metalayer export`: the facts of one revision as one object.
//!
//! The export lists the files, the definition sites, the references, and the edges. It prints
//! no source text. It never truncates, so it has no
//! `--limit`. The value is neutral: it holds no summary and no traversal policy.

use std::fmt::Write;
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy::model::{DeclKind, FileFacts, FileStatus, Reference, Site};
use scippy::store::{EdgeQuery, Facts};
use serde_json::{Map, Value, json};

use super::common::{CliError, Common, Output, execute};
use super::edges;
use super::reference::reference_value;

/// Print the files, the definition sites, the references, and the edges of the revision.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// The metalayer database.
    #[arg(long, value_name = "PATH")]
    db: std::path::PathBuf,
    /// Print one JSON envelope to the standard output stream.
    #[arg(long)]
    json: bool,
}

fn file_item(file: &FileFacts) -> Value {
    json!({
        "path": file.path.as_str(),
        "pack": file.pack,
        "language": file.language,
        "status": file.status.code(),
        "sha256": file.sha256,
        "size": file.size,
        "stale": file.stale,
    })
}

/// The definition sites of a file, without the sites of local symbols: such a symbol has no name
/// outside its file. The container of a site is the nearest one that the export lists. The ids
/// count from 1 over all files, and `first` is the id of the first site of the file.
fn site_items(facts: &Facts, file: &FileFacts, first: usize) -> Vec<Value> {
    let entity = |site: &Site| &facts.snapshot.entities[site.entity.0 as usize];
    let mut ids = Vec::with_capacity(file.sites.len());
    let mut next = first;
    for site in &file.sites {
        let listed = !entity(site).is_local();
        ids.push(listed.then_some(next));
        next += usize::from(listed);
    }
    let container = |site: &Site| {
        let mut holder = site.container;
        while let Some(c) = holder {
            if let Some(id) = ids[c as usize] {
                return Some(id);
            }
            holder = file.sites[c as usize].container;
        }
        None
    };
    let listed = file.sites.iter().zip(&ids);
    listed
        .filter_map(|(site, id)| {
            let entity = entity(site);
            Some(json!({
                "id": (*id)?,
                "symbol": entity.symbol,
                "kind": site.kind.code(),
                "symbol_kind": entity.kind.label,
                "name": entity.name,
                "file": file.path.as_str(),
                "extent": [site.extent.start, site.extent.end],
                "body": site.body.map(|body| [body.start, body.end]),
                "container": container(site),
            }))
        })
        .collect()
}

/// The reference item: the place, the target, and the shared projection.
fn reference_item(facts: &Facts, path: &str, r: &Reference) -> Value {
    let mut shared = reference_value(facts, r, |symbol| json!(symbol.symbol));
    let target = r.outcome.target().map(|t| facts.symbol(*t).symbol);
    let mut item = Map::new();
    item.insert("file".into(), json!(path));
    item.insert("span".into(), json!([r.span.start, r.span.end]));
    for key in ["kind", "outcome"] {
        item.insert(key.into(), shared.remove(key).unwrap_or(Value::Null));
    }
    item.insert("target".into(), json!(target));
    for key in ["candidates", "ambiguity", "unordered", "reason"] {
        item.insert(key.into(), shared.remove(key).unwrap_or(Value::Null));
    }
    Value::Object(item)
}

/// Check the sites of a file against the rules of the contract. A failure refuses the export.
///
/// - `export-extent`: an extent or a body lies outside its file, or a body lies outside its extent.
/// - `export-container`: the extent of a container does not hold the site. A site with no
///   container lies in the document root. Every site kind may have none.
/// - `export-module`: an indexed file has more than one module site, or its module site does not
///   span the whole file. A file with no module site is valid: a root `__init__.py` has none.
fn validate(facts: &Facts, file: &FileFacts) -> Result<(), CliError> {
    let path = &file.path;
    let size = file.size.filter(|_| file.status == FileStatus::Indexed);
    let modules = file
        .sites
        .iter()
        .filter(|s| s.kind == DeclKind::Module)
        .count();
    if file.status == FileStatus::Indexed && modules > 1 {
        return Err(CliError::new(
            "export-module",
            format!("the indexed file {path} has {modules} module sites; it allows at most one"),
        ));
    }
    for site in &file.sites {
        let extent = site.extent;
        let name = &facts.snapshot.entities[site.entity.0 as usize].name;
        let text = format!("{}..{}", extent.start, extent.end);
        if extent.start > extent.end || size.is_some_and(|size| u64::from(extent.end) > size) {
            return Err(CliError::new(
                "export-extent",
                format!("the extent {text} of {name:?} in {path} lies outside the file"),
            ));
        }
        if let Some(body) = site.body
            && (body.start > body.end || !extent.contains(body))
        {
            return Err(CliError::new(
                "export-extent",
                format!(
                    "the body {}..{} of {name:?} in {path} lies outside its extent {text}",
                    body.start, body.end
                ),
            ));
        }
        if let Some(c) = site.container
            && !file.sites[c as usize].extent.contains(extent)
        {
            return Err(CliError::new(
                "export-container",
                format!("the container of {name:?} in {path} does not hold it"),
            ));
        }
        if site.kind == DeclKind::Module
            && size.is_some_and(|size| (extent.start, u64::from(extent.end)) != (0, size))
        {
            return Err(CliError::new(
                "export-module",
                format!("the module site of {path} does not span the file"),
            ));
        }
    }
    Ok(())
}

fn build(facts: &Facts) -> Result<Output, CliError> {
    let snapshot = &facts.snapshot;
    let (mut files, mut sites, mut references) = (Vec::new(), Vec::new(), Vec::new());
    for file in &snapshot.files {
        validate(facts, file)?;
        let path = file.path.as_str();
        files.push(file_item(file));
        sites.extend(site_items(facts, file, sites.len() + 1));
        references.extend(
            file.references
                .iter()
                .map(|r| reference_item(facts, path, r)),
        );
    }
    let edges: Vec<Value> = facts
        .edges(&EdgeQuery::default())
        .into_iter()
        .map(|edge| edges::item(facts, edge))
        .collect();
    let mut text = String::new();
    let _ = writeln!(
        text,
        "files  {}\nsites  {}\nreferences  {}\nedges  {}",
        files.len(),
        sites.len(),
        references.len(),
        edges.len()
    );
    let value = json!({
        "files": files,
        "sites": sites,
        "references": references,
        "edges": edges,
    });
    Ok(Output::new(value, text))
}

pub fn run(args: Args) -> ExitCode {
    let common = Common {
        db: args.db,
        json: args.json,
        limit: None,
    };
    execute("export", &common, build)
}
