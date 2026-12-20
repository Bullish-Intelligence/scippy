//! `scippy metalayer export`: the facts of one revision as one object.
//!
//! The export lists the files, the definition sites, the references, and the edges. It reads
//! one revision in one transaction and prints no source text. It never truncates, so it has no
//! `--limit`. The value is neutral: it holds no summary and no traversal policy.

use std::collections::HashMap;
use std::fmt::Write;
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy_metalayer::{
    FileRecord, FileStatus, ReferenceQuery, ReferenceRecord, SiteRecord, StoredOutcome, View,
};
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

/// The name of the root that holds a file. `path` always starts at the project root. A file of
/// an extra root has the root name as its first folder, so the root is the longest shard that
/// holds the path. A file of the project root has the empty name.
fn root_of<'a>(path: &str, shards: &'a [String]) -> &'a str {
    shards
        .iter()
        .map(String::as_str)
        .filter(|shard| {
            path.strip_prefix(shard)
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|shard| shard.len())
        .unwrap_or("")
}

fn file_item(file: &FileRecord, shards: &[String]) -> Value {
    json!({
        "path": file.path,
        "root": root_of(&file.path, shards),
        "real_path": file.real_path,
        "pack": file.pack,
        "language": file.language,
        "status": file.status.as_str(),
        "sha256": file.sha256,
        "size": file.size,
        "stale": file.stale,
    })
}

/// The ids of the sites are their places in the sorted list, counted from 1.
fn site_item(id: usize, site: &SiteRecord, ids: &[usize]) -> Value {
    json!({
        "id": id,
        "symbol": site.symbol.symbol,
        "kind": site.kind,
        "symbol_kind": site.symbol_kind,
        "name": site.name,
        "file": site.path,
        "extent": [site.extent.0, site.extent.1],
        "body": site.body.map(|(start, end)| [start, end]),
        "container": site.container.map(|c| ids[c]),
    })
}

/// The reference item: the place, the target, and the shared projection. The keys keep the
/// order of the earlier export, so that the bytes of an unchanged reference stay the same.
fn reference_item(r: &ReferenceRecord) -> Value {
    let mut shared = reference_value(r, |symbol| json!(symbol.symbol));
    let target = match &r.outcome {
        StoredOutcome::Resolved { target, .. } => Some(target.symbol.clone()),
        _ => None,
    };
    let mut item = Map::new();
    item.insert("file".into(), json!(r.path));
    item.insert("span".into(), json!([r.span.0, r.span.1]));
    for key in ["kind", "outcome"] {
        item.insert(key.into(), shared.remove(key).unwrap_or(Value::Null));
    }
    item.insert("target".into(), json!(target));
    for key in ["candidates", "ambiguity", "unordered", "reason", "limited"] {
        item.insert(key.into(), shared.remove(key).unwrap_or(Value::Null));
    }
    Value::Object(item)
}

fn invalid(kind: &'static str, message: String) -> CliError {
    CliError::new(kind, message)
}

/// Check the sites against the rules of the contract. A failure refuses the export.
///
/// - `export-extent`: an extent or a body lies outside its file, or a body lies outside its extent.
/// - `export-container`: a container lies in another file, or its extent does not hold the site.
///   A site with no container lies in the document root. Every site kind may have none.
/// - `export-module`: an indexed file has more than one module site, or its module site does not
///   span the whole file. A file with no module site is valid: a root `__init__.py` has none.
fn validate(files: &[FileRecord], sites: &[SiteRecord]) -> Result<(), CliError> {
    let by_path: HashMap<&str, &FileRecord> = files.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut modules: HashMap<&str, usize> = HashMap::new();
    for site in sites.iter().filter(|s| s.kind == "module") {
        *modules.entry(site.path.as_str()).or_default() += 1;
    }
    let with_sites: std::collections::BTreeSet<&str> =
        sites.iter().map(|s| s.path.as_str()).collect();
    for path in with_sites {
        let indexed = by_path
            .get(path)
            .is_some_and(|f| f.status == FileStatus::Indexed);
        let count = modules.get(path).copied().unwrap_or(0);
        if indexed && count > 1 {
            return Err(invalid(
                "export-module",
                format!("the indexed file {path} has {count} module sites; it allows at most one"),
            ));
        }
    }
    for site in sites {
        let Some(file) = by_path.get(site.path.as_str()) else {
            return Err(invalid(
                "export-extent",
                format!(
                    "a site lies in {:?}, which is not in the manifest",
                    site.path
                ),
            ));
        };
        let (start, end) = site.extent;
        let size = file.size.filter(|_| file.status == FileStatus::Indexed);
        if start > end || size.is_some_and(|size| u64::from(end) > size) {
            return Err(invalid(
                "export-extent",
                format!(
                    "the extent {start}..{end} of {:?} in {} lies outside the file",
                    site.name, site.path
                ),
            ));
        }
        if let Some((body_start, body_end)) = site.body
            && (body_start > body_end || body_start < start || end < body_end)
        {
            return Err(invalid(
                "export-extent",
                format!(
                    "the body {body_start}..{body_end} of {:?} in {} lies outside its extent {start}..{end}",
                    site.name, site.path
                ),
            ));
        }
        if let Some(c) = site.container {
            let outer = &sites[c];
            if outer.path != site.path || outer.extent.0 > start || end > outer.extent.1 {
                return Err(invalid(
                    "export-container",
                    format!(
                        "the container of {:?} in {} is in another file or does not hold it",
                        site.name, site.path
                    ),
                ));
            }
        }
        if site.kind == "module" && size.is_some_and(|size| site.extent != (0, size as u32)) {
            return Err(invalid(
                "export-module",
                format!("the module site of {} does not span the file", site.path),
            ));
        }
    }
    Ok(())
}

fn build(view: &View<'_>) -> Result<Output, CliError> {
    let files = view.files(None)?;
    let shards = view.root_set()?.shards;
    let sites = view.sites()?;
    validate(&files, &sites)?;
    let references = view.references(ReferenceQuery::default())?;
    let edge_records = view.edges(None)?;
    let ids: Vec<usize> = (1..=sites.len()).collect();
    let mut edge_items = Vec::with_capacity(edge_records.len());
    for edge in &edge_records {
        edge_items.push(edges::item(view, edge)?);
    }
    let value = json!({
        "files": files.iter().map(|f| file_item(f, &shards)).collect::<Vec<_>>(),
        "sites": sites
            .iter()
            .zip(&ids)
            .map(|(s, &id)| site_item(id, s, &ids))
            .collect::<Vec<_>>(),
        "references": references.iter().map(reference_item).collect::<Vec<_>>(),
        "edges": edge_items,
    });
    let mut text = String::new();
    let _ = writeln!(
        text,
        "files  {}\nsites  {}\nreferences  {}\nedges  {}",
        files.len(),
        sites.len(),
        references.len(),
        edge_records.len()
    );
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
