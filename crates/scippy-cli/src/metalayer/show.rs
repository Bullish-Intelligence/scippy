//! `scippy metalayer show`: the revision, the flags, and the counts.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::process::ExitCode;

use clap::Args as ClapArgs;
use scippy::model::sha256_hex;
use scippy::store::{FACTS_VERSION, Facts};
use serde_json::json;

use super::common::{CliError, Common, Output, POSITION_ENCODING, execute};

/// Print the revision, the root set, the flags, and the counts.
#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(flatten)]
    common: Common,
}

pub fn run(args: Args) -> ExitCode {
    execute("show", &args.common, |facts| {
        let Facts { revision, snapshot } = facts;
        let run = &snapshot.run;
        let counts = facts.counts();
        let value = json!({
            "strict": revision.strict,
            "project_root_only": run.root_mode.is_project_only(),
            "roots_links_only": run.root_mode.is_links_only(),
            "counts": {
                "files": counts.files,
                "symbols": counts.symbols,
                "references": counts.references,
                "edges": counts.edges,
                "diagnostics": counts.diagnostics,
            },
        });
        let group = |map: &BTreeMap<&str, usize>| {
            map.iter()
                .map(|(key, n)| format!("{key}={n}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut text = String::new();
        let mut line = |name: &str, value: &dyn std::fmt::Display| {
            writeln!(text, "{name}  {value}").map_err(|e| CliError::new("io", e.to_string()))
        };
        line("revision", &revision.id)?;
        line("created_at", &revision.created_at)?;
        line("tool_version", &run.tool_version)?;
        line("input_digest", &revision.digest)?;
        line("scip_sha256", &revision.scip_sha256)?;
        line("scip_size", &revision.scip_size)?;
        line("project_root", &run.project_root)?;
        line("root_key", &sha256_hex(run.project_root.as_bytes()))?;
        let shards = if run.shards.is_empty() {
            "-".to_owned()
        } else {
            run.shards.join(" ")
        };
        line("shards", &shards)?;
        line("input_complete", &snapshot.input_complete())?;
        line("analysis_exact", &snapshot.analysis_exact())?;
        line("strict", &revision.strict)?;
        line("project_root_only", &run.root_mode.is_project_only())?;
        line("roots_links_only", &run.root_mode.is_links_only())?;
        line("position_encoding", &POSITION_ENCODING)?;
        line("schema_version", &FACTS_VERSION)?;
        line("files", &group(&counts.files))?;
        line("symbols", &counts.symbols)?;
        line("references", &group(&counts.references))?;
        line("edges", &group(&counts.edges))?;
        line("diagnostics", &group(&counts.diagnostics))?;
        Ok(Output::new(value, text))
    })
}
