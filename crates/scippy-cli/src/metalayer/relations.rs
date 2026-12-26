//! `scippy metalayer relations`: the aggregated file-to-symbol relations.

use std::fmt::Write;
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy::model::ReferenceUse;
use scippy::store::{Relation, RelationQuery};
use serde_json::{Value, json};

use super::common::{Common, Output, execute, list_value, target_option, target_value};

/// The kinds of a relation, in the order of the contract.
const KINDS: [ReferenceUse; 4] = [
    ReferenceUse::Import,
    ReferenceUse::Use,
    ReferenceUse::Link,
    ReferenceUse::Embed,
];

/// List the relations from files to symbols, sorted by path, target symbol, and kind.
#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(flatten)]
    common: Common,
    /// Keep the relations of this source file.
    #[arg(long, value_name = "PATH")]
    from: Option<String>,
    /// Keep the relations to this target symbol (a SCIP symbol string).
    #[arg(long, value_name = "SYMBOL")]
    to: Option<String>,
    /// The file of a local target. A local symbol needs it.
    #[arg(long, value_name = "PATH", requires = "to")]
    to_file: Option<String>,
    /// Keep the relations to targets with this exact display name.
    #[arg(long, value_name = "NAME")]
    target_name: Option<String>,
    /// Keep this kind: import, use, link, or embed. Repeat the option to keep several kinds.
    #[arg(long, value_name = "KIND", value_parser = clap::builder::PossibleValuesParser::new(KINDS.map(ReferenceUse::code)))]
    kind: Vec<String>,
    /// Keep the relations to external targets: no document of the project defines them.
    #[arg(long, conflicts_with = "internal")]
    external: bool,
    /// Keep the relations to internal targets: a document of the project defines them.
    #[arg(long)]
    internal: bool,
}

fn item(relation: &Relation<'_>) -> Value {
    json!({
        "path": relation.path,
        "target": target_value(relation.target),
        "kind": relation.usage.code(),
        "supports": relation.supports,
        "limited": relation.limited,
    })
}

pub fn run(args: Args) -> ExitCode {
    execute("relations", &args.common, |facts| {
        let relations = facts.relations(&RelationQuery {
            path: args.from.as_deref(),
            target: target_option(&args.to, &args.to_file)?,
            target_name: args.target_name.as_deref(),
            kinds: KINDS
                .into_iter()
                .filter(|kind| args.kind.iter().any(|text| text == kind.code()))
                .collect(),
            external: match (args.external, args.internal) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
        });
        let value = list_value(relations.iter().map(item).collect(), args.common.limit);
        let kept = value["items"].as_array().map_or(0, Vec::len);
        let mut text = String::new();
        for relation in relations.iter().take(kept) {
            let _ = writeln!(
                text,
                "{}  {}  {}  x{}",
                relation.path,
                relation.usage.code(),
                relation.target.symbol,
                relation.supports
            );
        }
        if kept < relations.len() {
            let _ = writeln!(text, "# truncated: {kept} of {}", relations.len());
        }
        Ok(Output::new(value, text))
    })
}
