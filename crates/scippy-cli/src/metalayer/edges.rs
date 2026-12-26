//! `scippy metalayer edges`: single edges, one site each.

use std::fmt::Write;
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy::model::{Edge, EdgeKind};
use scippy::store::{EdgeQuery, Facts};
use serde_json::{Value, json};

use super::common::{Common, Output, execute, list_value, symbol_value, target_option};

/// List single edges, sorted by path, span, kind, source, and target.
#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(flatten)]
    common: Common,
    /// Keep this kind: import, inheritance, override, alias, link, or embed. Repeat the option
    /// to keep several kinds.
    #[arg(long, value_name = "K", value_parser = clap::builder::PossibleValuesParser::new(EdgeKind::ALL.map(EdgeKind::code)))]
    kind: Vec<String>,
    /// Keep the edges of this source file.
    #[arg(long, value_name = "PATH")]
    from: Option<String>,
    /// Keep the edges to this target symbol (a SCIP symbol string).
    #[arg(long, value_name = "SYMBOL")]
    to: Option<String>,
    /// The file of a local target. A local symbol needs it.
    #[arg(long, value_name = "PATH", requires = "to")]
    to_file: Option<String>,
    /// Keep the edges with this state: resolved, missing, ambiguous, or none.
    #[arg(long, value_name = "S")]
    state: Option<String>,
}

pub(super) fn item(facts: &Facts, edge: &Edge) -> Value {
    let symbol = |target| facts.symbol(target);
    let target = edge.to.target().copied().map(symbol);
    let site = matches!(edge.kind, EdgeKind::Link | EdgeKind::Embed);
    let link = edge.link.clone().unwrap_or_default();
    let mut candidates: Vec<_> = edge.to.candidates().iter().copied().map(symbol).collect();
    candidates.sort();
    json!({
        "kind": edge.kind.code(),
        "path": facts.path(edge.file),
        "span": edge.span.map(|span| [span.start, span.end]),
        "source": edge.from.map(symbol).map(symbol_value),
        "target": target.map(symbol_value),
        "target_path": target.filter(|_| site).and_then(|t| t.defined_in),
        "anchor": link.anchor.map(symbol).map(|anchor| json!({
            "symbol": anchor.symbol,
            "file": anchor.file,
            "kind": anchor.kind,
            "display_name": anchor.name,
        })),
        "link_kind": link.kind,
        "label": link.label,
        "state": link.state,
        "anchor_state": link.anchor_state,
        "candidates": candidates.iter().map(|c| json!({
            "symbol": c.symbol,
            "file": c.file,
            "path": c.defined_in,
        })).collect::<Vec<_>>(),
    })
}

pub fn run(args: Args) -> ExitCode {
    execute("edges", &args.common, |facts| {
        let edges = facts.edges(&EdgeQuery {
            kinds: args
                .kind
                .iter()
                .filter_map(|k| EdgeKind::from_code(k))
                .collect(),
            path: args.from.as_deref(),
            target: target_option(&args.to, &args.to_file)?,
            state: args.state.as_deref(),
        });
        let value = list_value(
            edges.iter().map(|edge| item(facts, edge)).collect(),
            args.common.limit,
        );
        let kept = value["items"].as_array().map_or(0, Vec::len);
        let mut text = String::new();
        for edge in edges.iter().take(kept) {
            let _ = writeln!(
                text,
                "{}  {}  {}  {}  {}",
                facts.path(edge.file),
                edge.span.map_or("-".to_owned(), |span| format!(
                    "{}..{}",
                    span.start, span.end
                )),
                edge.kind.code(),
                edge.link
                    .as_ref()
                    .and_then(|link| link.state.as_deref())
                    .unwrap_or("-"),
                edge.to
                    .target()
                    .map_or("-", |target| facts.symbol(*target).symbol),
            );
        }
        if kept < edges.len() {
            let _ = writeln!(text, "# truncated: {kept} of {}", edges.len());
        }
        Ok(Output::new(value, text))
    })
}
