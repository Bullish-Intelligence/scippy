//! `scippy metalayer explain`: why does file F depend on symbol S.
//!
//! The value holds the file, the target, the matching relations, and the supports. Each support
//! has its source line and column, and the reference at the same span. The command does not use
//! `--limit`: the value is one record, not a list.

use std::fmt::Write;
use std::path::Path;
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy::model::{FileFacts, Outcome, Span};
use scippy::store::{Facts, Relation, RelationQuery, Source, Symbol, source};
use serde_json::{Value, json};

use super::common::{CliError, Common, Output, execute, symbol_value, target_value};
use super::files;
use super::reference::reference_value;

/// Explain why a file depends on a symbol.
#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(flatten)]
    common: Common,
    /// The file that depends on the symbol.
    #[arg(long, value_name = "PATH")]
    from: String,
    /// The symbol string of the target.
    #[arg(long, value_name = "SYMBOL")]
    to: String,
    /// The file of the target, for a local symbol (`local N`).
    #[arg(long, value_name = "PATH")]
    to_file: Option<String>,
}

/// The text of a symbol for the human mode. A local symbol shows its file.
fn symbol_text(symbol: &str, file: Option<&str>) -> String {
    match file {
        Some(file) => format!("{symbol} ({file})"),
        None => symbol.to_owned(),
    }
}

/// The 1-based line and column of a byte offset, or `None` when the offset is not a position
/// in the text. The column counts characters, not bytes.
fn position(text: &str, offset: u32) -> Option<(usize, usize)> {
    let before = text.get(..usize::try_from(offset).ok()?)?;
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    Some((line, before[start..].chars().count() + 1))
}

/// The state of the source file against the stored hash, and its text when it matches.
struct Text {
    state: &'static str,
    text: Option<String>,
}

impl Text {
    fn read(facts: &Facts, file: &FileFacts, needed: bool) -> Result<Self, CliError> {
        // A file without a stored hash has no reference, so nothing needs its text.
        if !needed || file.sha256.is_none() {
            return Ok(Self {
                state: "ok",
                text: None,
            });
        }
        let (state, text) = match source(Path::new(&facts.snapshot.run.project_root), file)? {
            Source::Verified(text) => ("ok", Some(text)),
            Source::Changed => ("changed", None),
            Source::Missing => ("missing", None),
        };
        Ok(Self { state, text })
    }

    /// The line and column of a span start, or two nulls.
    fn at(&self, span: Span) -> (Value, Value) {
        match self.text.as_deref().and_then(|t| position(t, span.start)) {
            Some((line, column)) => (json!(line), json!(column)),
            None => (Value::Null, Value::Null),
        }
    }
}

pub fn run(args: Args) -> ExitCode {
    execute("explain", &args.common, |facts| {
        let file = facts.file(&args.from).ok_or_else(|| {
            CliError::not_found(format!("no file {:?} in the manifest", args.from))
        })?;
        let wanted = (args.to.as_str(), args.to_file.as_deref());
        let target = facts.find(wanted.0, wanted.1).ok_or_else(|| {
            let hint = if args.to.starts_with("local ") && args.to_file.is_none() {
                "; a local symbol needs --to-file"
            } else {
                ""
            };
            CliError::not_found(format!(
                "no symbol {:?} in this revision{hint}",
                symbol_text(wanted.0, wanted.1)
            ))
        })?;
        let symbol = facts.symbol(target);

        let relations = facts.relations(&RelationQuery {
            path: Some(&args.from),
            target: Some(wanted),
            ..Default::default()
        });
        let supports: Vec<_> = facts
            .supports(file)
            .filter(|(_, t)| *t == target)
            .map(|(reference, _)| reference)
            .collect();
        let ambiguous: Vec<_> = file
            .references
            .iter()
            .filter(|r| r.outcome.candidates().contains(&target))
            .collect();
        let text = Text::read(facts, file, !supports.is_empty() || !ambiguous.is_empty())?;

        let support_items: Vec<Value> = supports
            .iter()
            .map(|r| {
                let (line, column) = text.at(r.span);
                json!({
                    "kind": r.usage.code(),
                    "span": [r.span.start, r.span.end],
                    "limited": r.outcome.limit().map(|bound| bound.code()),
                    "line": line,
                    "column": column,
                    "reference": reference_value(facts, r, symbol_value),
                })
            })
            .collect();
        let ambiguous_items: Vec<Value> = ambiguous
            .iter()
            .map(|r| {
                let (line, column) = text.at(r.span);
                json!({
                    "span": [r.span.start, r.span.end],
                    "line": line,
                    "column": column,
                    "reference": reference_value(facts, r, symbol_value),
                })
            })
            .collect();
        let unresolved_in_file = relations.is_empty().then(|| {
            file.references
                .iter()
                .filter(|r| {
                    matches!(
                        r.outcome,
                        Outcome::Unresolved { .. } | Outcome::Ambiguous { .. }
                    )
                })
                .count()
        });

        let mut human = String::new();
        write_human(
            &mut human,
            &args.from,
            &symbol,
            &relations,
            &support_items,
            &ambiguous_items,
            unresolved_in_file,
            text.state,
        )
        .map_err(|e| CliError::new("io", e.to_string()))?;

        let value = json!({
            "file": files::item(file),
            "target": target_value(symbol),
            "source": text.state,
            "relations": relations
                .iter()
                .map(|r| json!({"kind": r.usage.code(), "supports": r.supports, "limited": r.limited}))
                .collect::<Vec<_>>(),
            "supports": support_items,
            "ambiguous": ambiguous_items,
            "unresolved_in_file": unresolved_in_file,
        });
        Ok(Output::new(value, human))
    })
}

/// The place of an item for the human mode: `path:line:column`, or `path@start-end` when the
/// source does not match the stored hash.
fn place(path: &str, item: &Value) -> String {
    match (item["line"].as_u64(), item["column"].as_u64()) {
        (Some(line), Some(column)) => format!("{path}:{line}:{column}"),
        _ => format!("{path}@{}-{}", item["span"][0], item["span"][1]),
    }
}

fn reference_text(reference: &Value) -> String {
    let mut text = format!(
        "{} {}",
        reference["kind"].as_str().unwrap_or("-"),
        reference["outcome"].as_str().unwrap_or("-")
    );
    if let Some(ambiguity) = reference["ambiguity"].as_str() {
        let _ = write!(text, " ambiguity={ambiguity}");
    }
    if reference["unordered"].as_bool() == Some(true) {
        text.push_str(" unordered");
    }
    if let Some(reason) = reference["reason"].as_str() {
        let _ = write!(text, " {reason}");
    }
    if let Some(limited) = reference["limited"].as_str() {
        let _ = write!(text, " limited={limited}");
    }
    text
}

#[allow(clippy::too_many_arguments)]
fn write_human(
    out: &mut String,
    path: &str,
    target: &Symbol<'_>,
    relations: &[Relation<'_>],
    supports: &[Value],
    ambiguous: &[Value],
    unresolved_in_file: Option<usize>,
    source: &str,
) -> std::fmt::Result {
    writeln!(
        out,
        "{}  depends on  {}  {} {}{}",
        path,
        symbol_text(target.symbol, target.file),
        target.kind,
        if target.name.is_empty() {
            "-"
        } else {
            target.name
        },
        match target.defined_in {
            Some(path) => format!("  defined in {path}"),
            None => "  external".to_owned(),
        },
    )?;
    if source != "ok" {
        writeln!(out, "source  {source}; the lines and columns are unknown")?;
    }
    if relations.is_empty() {
        writeln!(out, "no relation")?;
    }
    for relation in relations {
        writeln!(
            out,
            "relation  {}  x{}  limited {}",
            relation.usage.code(),
            relation.supports,
            relation.limited
        )?;
    }
    for support in supports {
        write!(
            out,
            "  {}  {}",
            place(path, support),
            support["kind"].as_str().unwrap_or("-")
        )?;
        if let Some(limited) = support["limited"].as_str() {
            write!(out, "  limited={limited}")?;
        }
        writeln!(out, "  [{}]", reference_text(&support["reference"]))?;
    }
    for item in ambiguous {
        write!(
            out,
            "  maybe  {}  [{}]  candidates",
            place(path, item),
            reference_text(&item["reference"]),
        )?;
        for candidate in item["reference"]["candidates"]
            .as_array()
            .into_iter()
            .flatten()
        {
            write!(out, " {}", candidate["symbol"].as_str().unwrap_or("-"))?;
        }
        writeln!(out)?;
    }
    if let Some(count) = unresolved_in_file {
        writeln!(
            out,
            "unresolved or ambiguous references in the file  {count}"
        )?;
    }
    Ok(())
}
