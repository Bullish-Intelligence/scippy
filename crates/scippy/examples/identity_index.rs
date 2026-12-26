//! Index a project and bind it, with the arguments that `scripts/identity_eval.py` uses:
//!
//! `identity_index index ROOT --output FILE [--metalayer DB [--identity ID | --no-identity]]`
//!
//! It runs the library in place of the command line, so that the evaluation measures the
//! rebinding of `scippy-store`:
//! `SCIPPY=target/release/examples/identity_index scripts/identity-eval.sh replay ...`
//!
//! `SCIPPY_IDENTITY_MIN_BODY_TOKENS` sets the smallest body that a body digest can bind. The
//! exit code is 0 for a complete run, 3 for a run that lost input, and 1 for a failure.

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use scippy::store::{FactsStore, MIN_BODY_TOKENS};
use scippy::{Databases, Scippy};

#[derive(Default)]
struct Args {
    root: PathBuf,
    output: Option<PathBuf>,
    facts: Option<PathBuf>,
    identity: Option<PathBuf>,
    no_identity: bool,
}

fn args() -> Result<Args, String> {
    let mut given = std::env::args_os().skip(1);
    if given.next().is_none_or(|command| command != "index") {
        return Err("usage: identity_index index ROOT --output FILE [--metalayer DB]".into());
    }
    let mut args = Args::default();
    while let Some(arg) = given.next() {
        let mut value = || {
            given
                .next()
                .map(PathBuf::from)
                .ok_or_else(|| format!("{arg:?} needs a value"))
        };
        match arg.to_str() {
            Some("--output") => args.output = Some(value()?),
            Some("--metalayer") => args.facts = Some(value()?),
            Some("--identity") => args.identity = Some(value()?),
            Some("--no-identity") => args.no_identity = true,
            Some(flag) if flag.starts_with('-') => return Err(format!("unknown flag {flag}")),
            _ => args.root = PathBuf::from(&arg),
        }
    }
    Ok(args)
}

/// Run the library. `true` means that the run read all its input.
fn run() -> Result<bool, Box<dyn Error>> {
    let args = args()?;
    // The times go to standard error when this variable is set.
    let timed = std::env::var_os("SCIPPY_IDENTITY_TIMES").is_some();
    let start = Instant::now();
    let indexed = Scippy::open(&args.root).index()?;
    if timed {
        eprintln!("index {:?}", start.elapsed());
    }
    if let Some(output) = &args.output {
        indexed.write_scip(output)?;
    }
    if let Some(facts) = args.facts {
        let start = Instant::now();
        if args.no_identity {
            FactsStore::open(&facts)?.publish(indexed.snapshot())?;
        } else {
            let mut databases = Databases::new(facts);
            if let Some(identity) = args.identity {
                databases.identity = identity;
            }
            databases.min_body_tokens = std::env::var("SCIPPY_IDENTITY_MIN_BODY_TOKENS")
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .unwrap_or(MIN_BODY_TOKENS);
            let published = indexed.publish(&databases)?;
            if timed {
                eprintln!("{:?}", published.bind);
            }
        }
        if timed {
            eprintln!("publish {:?}", start.elapsed());
        }
    }
    Ok(indexed.input_complete())
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("identity_index: {error}");
            ExitCode::FAILURE
        }
    }
}
