//! The `scippy` command.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use scippy_core::{IndexRequest, LimitOverrides, RootMode};
use scippy_metalayer::{
    IndexFailure, IndexRun, PublishTarget, Strictness, default_identity_path, index_and_publish,
};

use index_output::RunOutput;
use registry::registry;

mod index_output;
mod metalayer;
mod registry;

#[derive(Parser)]
#[command(
    name = "scippy",
    version,
    about = "Produce a SCIP index of a source tree"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Index a project and write a SCIP file.
    ///
    /// Exit codes: 0 when the run is complete; 3 when it finished with lost input or an inexact
    /// analysis; 1 when it failed, also for `--strict` with lost input; 2 for a usage error. A note
    /// that is not UTF-8 or is a symbolic link gives a warning and keeps the code 0.
    Index(Box<IndexArgs>),
    /// List the built-in language packs.
    Languages,
    /// Query a metalayer database.
    Metalayer(metalayer::MetalayerArgs),
}

#[derive(Args)]
struct IndexArgs {
    /// The project root directory.
    #[arg(value_name = "PROJECT_ROOT")]
    project_root: PathBuf,
    /// The SCIP file to write.
    #[arg(long, short, default_value = "index.scip")]
    output: PathBuf,
    /// Skip a file larger than this many bytes. The default is 1 MiB.
    #[arg(long)]
    max_file_bytes: Option<u64>,
    /// Stop to accept files of a language when its accepted files would exceed this many bytes.
    /// Each language pack has its own total. The default is 32 MiB, and 256 MiB for notes.
    #[arg(long)]
    max_total_bytes: Option<u64>,
    /// The package name of the symbols. Each language pack has a default.
    #[arg(long)]
    package_name: Option<String>,
    /// The package version of the symbols.
    #[arg(long)]
    package_version: Option<String>,
    /// Write one line for each reference location to this file. It is a debugging report.
    #[arg(long)]
    trace: Option<PathBuf>,
    /// Index this many shards at once. The default is the number of logical cores. The output is
    /// the same for every value.
    #[arg(long, short, value_parser = clap::value_parser!(u64).range(1..))]
    jobs: Option<u64>,
    /// Publish the analysis to this metalayer SQLite database.
    #[arg(long)]
    metalayer: Option<PathBuf>,
    /// Fail when the run lost input, with or without `--metalayer`. Lost input means a file that
    /// the run skipped or could not parse, or an error diagnostic. A failed run writes no SCIP
    /// file and opens no database. Both stay as they were. The flag excludes `--strict-scope`:
    /// use `--strict-scope .` or `--strict` alone.
    #[arg(long, conflicts_with = "strict_scope")]
    strict: bool,
    /// Fail only when the run lost input inside this path prefix. Repeat the flag for more
    /// than one prefix. A lost file (status `skipped` or `failed`) lies inside when its path
    /// does. A loss lies inside when its path and a prefix contain one another. A loss with no
    /// path applies to every prefix. A prefix matches whole path segments: `1_Projects` does not
    /// match `1_Projects2`. The flag is a strict run that is narrowed to the selection, so it
    /// excludes `--strict`. The failure names the lost files, the diagnostics, and the losses
    /// inside. With `--json`, the error envelope holds them in `error.strict_scope`. The flag
    /// `input_complete` still tells the whole run, and a passed run with lost input elsewhere
    /// still exits with code 3. The revision records `strict` as false, because it does not
    /// store the prefixes. The prefix `.` selects the whole project: it refuses as `--strict`
    /// does, and the revision records `strict` as true.
    #[arg(long = "strict-scope", value_name = "PATH_PREFIX")]
    strict_scope: Vec<String>,
    /// Index the project root only. Ignore every extra root that a pack names. A link that
    /// would reach an extra root is missing. The revision and the `--json` value record the
    /// flag. The root set key stays the project root, so a later run without the flag needs no
    /// `--replace-root-set`.
    #[arg(long, conflicts_with = "roots_links_only")]
    project_root_only: bool,
    /// Index the project root and keep the extra roots as link targets. No source file of a
    /// root is parsed or resolved. A link to a file of a root resolves, and the file is a stub
    /// document. The revision and the `--json` value record the flag. The root set key stays
    /// the project root. The flag excludes `--project-root-only`.
    #[arg(long, conflicts_with = "project_root_only")]
    roots_links_only: bool,
    /// Print one JSON envelope to the standard output stream, in place of the text summary. A
    /// failed run prints an error envelope. The diagnostics also go to the standard error
    /// stream.
    #[arg(long)]
    json: bool,
    /// Replace the root set of the metalayer database when it holds another project root.
    /// Without this flag, the run fails and keeps the database.
    #[arg(long, requires = "metalayer")]
    replace_root_set: bool,
    /// Keep entity ids in this identity store. The default is beside the metalayer database:
    /// `<name>.identity.db`. The store keeps the ids across edits, moves, and renames.
    #[arg(long, requires = "metalayer", conflicts_with = "no_identity")]
    identity: Option<PathBuf>,
    /// Publish without the identity store. The run does not rebind entities.
    #[arg(long, requires = "metalayer")]
    no_identity: bool,
}

/// Make a path absolute and resolve the links of its longest existing parent.
/// The file at the path may not exist yet.
fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut tail: Vec<OsString> = Vec::new();
    let mut head = absolute.as_path();
    loop {
        if let Ok(real) = head.canonicalize() {
            return tail.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_owned());
                head = parent;
            }
            _ => return absolute,
        }
    }
}

/// The path with `suffix` added to its file name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

/// The identity store of a run: the `--identity` path, or the default beside the metalayer
/// database. `None` when the run has no database or has `--no-identity`.
fn identity_path(args: &IndexArgs) -> Option<PathBuf> {
    let metalayer = args.metalayer.as_ref()?;
    if args.no_identity {
        return None;
    }
    Some(
        args.identity
            .clone()
            .unwrap_or_else(|| default_identity_path(metalayer)),
    )
}

/// Refuse two output paths that name the same file. A SQLite database also owns the
/// `-wal`, `-shm`, and `-journal` files beside it.
fn check_paths(args: &IndexArgs) -> Result<(), String> {
    let mut named: Vec<(&str, PathBuf)> = vec![("--output", resolve(&args.output))];
    if let Some(path) = &args.trace {
        named.push(("--trace", resolve(path)));
    }
    if let Some(path) = &args.metalayer {
        named.push(("--metalayer", resolve(path)));
    }
    if let Some(path) = identity_path(args) {
        named.push(("--identity", resolve(&path)));
    }
    for (i, (first, a)) in named.iter().enumerate() {
        for (second, b) in &named[i + 1..] {
            if a == b {
                return Err(format!(
                    "{first} and {second} name the same file: {}",
                    a.display()
                ));
            }
        }
    }
    for (database, base) in &named {
        if !["--metalayer", "--identity"].contains(database) {
            continue;
        }
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = with_suffix(base, suffix);
            if let Some((other, _)) = named.iter().find(|(_, path)| *path == sidecar) {
                return Err(format!(
                    "{other} names a SQLite file of the {database} database: {}",
                    sidecar.display()
                ));
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Languages => {
            for pack in registry() {
                println!("{}", pack.id());
            }
            ExitCode::SUCCESS
        }
        Command::Metalayer(args) => metalayer::run(args),
        Command::Index(args) => {
            if let Err(message) = check_paths(&args) {
                eprintln!("scippy: {message}");
                return ExitCode::FAILURE;
            }
            let identity = identity_path(&args);
            let IndexArgs {
                project_root,
                output,
                max_file_bytes,
                max_total_bytes,
                package_name,
                package_version,
                trace,
                jobs,
                metalayer,
                strict,
                strict_scope,
                project_root_only,
                roots_links_only,
                json,
                replace_root_set,
                identity: _,
                no_identity: _,
            } = *args;
            // The clap rules keep the two root flags apart.
            let Some(root_mode) = RootMode::from_flags(project_root_only, roots_links_only) else {
                eprintln!("scippy: --project-root-only and --roots-links-only exclude each other");
                return ExitCode::from(2);
            };
            let mut request = IndexRequest::new(project_root, output);
            request.root_mode = root_mode;
            // A pack that is active for the project can suggest limits. A flag wins over it. The
            // run prepares each pack once and applies the limits itself.
            request.limit_overrides = Some(LimitOverrides {
                max_file_bytes,
                max_total_bytes,
            });
            request.package_name = package_name;
            request.package_version = package_version;
            request.trace = trace;
            if let Some(jobs) = jobs {
                request.jobs = usize::try_from(jobs).unwrap_or(usize::MAX);
            }
            // The library applies `--strict` itself, so that the CLI can print the diagnostics
            // first. Every run needs the snapshot flags for its exit code.
            let target = metalayer.map(|database| PublishTarget {
                database,
                identity,
                replace_root_set,
            });
            let strictness = match Strictness::from_flags(strict, &strict_scope) {
                Ok(strictness) => strictness,
                Err(message) => {
                    eprintln!("scippy: {message}");
                    return ExitCode::from(2);
                }
            };
            let indexed = index_and_publish(&request, &registry(), &strictness, target.as_ref());
            match indexed {
                Ok(IndexRun {
                    report,
                    facts,
                    publication,
                }) => {
                    for diagnostic in &report.diagnostics {
                        eprintln!("{diagnostic}");
                    }
                    let run = RunOutput {
                        report,
                        output: request.output,
                        publication,
                        strict_scope: facts.strict_scope.clone(),
                    };
                    if json {
                        println!("{}", run.envelope(&facts));
                    } else {
                        print!("{}", run.text());
                    }
                    index_output::exit_code(&facts)
                }
                Err(IndexFailure {
                    error,
                    diagnostics,
                    strict_scope,
                }) => {
                    for diagnostic in &diagnostics {
                        eprintln!("{diagnostic}");
                    }
                    if let Some(scope) = &strict_scope {
                        eprintln!(
                            "scippy: lost input inside the selection {}:",
                            scope.prefixes.join(", ")
                        );
                        for line in scope.lines() {
                            eprintln!("  {line}");
                        }
                    }
                    if json {
                        println!(
                            "{}",
                            index_output::error_envelope(error, strict_scope.as_deref())
                        );
                    } else {
                        eprintln!("scippy: {error}");
                    }
                    ExitCode::FAILURE
                }
            }
        }
    }
}
