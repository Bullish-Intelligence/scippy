//! The orchestration of one run: discover, index each pack, merge, and write.

use super::finish::lose;
use super::inputs::read_support_inputs;
use super::native::index_native_pack;
use super::stack::index_pack;
use super::stagelog::StageLog;
use super::{PackIndex, PackRoute, PackRun, prepare_packs};
use crate::IndexRequest;
use crate::bindings::ResolveMemo;
use crate::cache::CacheGate;
use crate::emit::{Document, SymbolInfo};
use crate::error::ScippyError;
use crate::identity::SymbolId;
use crate::language::{
    DependencyAlias, Engine, ExtraFile, IdentityFamily, LanguagePack, PreparedPack,
};
use crate::loss::InputLoss;
use crate::project::{self, Discovery, FoundFile, ProjectRelativePath, Router};
use crate::report::{Diagnostic, IndexReport, Severity, Stage};
use crate::result::AnalysisResult;
use crate::snapshot::{AnalysisInput, Capture, RunContext};
use crate::source::SourceStore;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

/// The prepared packs, the discovered files, and the captured support inputs of one project.
///
/// [`PreparedWorkspace::new`] reads and parses the pack configuration, walks the project, and
/// hashes the support files. It reads no source file and writes nothing. [`analyze`] takes the
/// workspace by shared reference. The workspace keeps the source text that the analysis reads,
/// so a second analysis of the same workspace sees the same input.
pub struct PreparedWorkspace<'a> {
    request: IndexRequest,
    /// The packs that are enabled for the project, in the order of the caller.
    languages: Vec<&'a dyn LanguagePack>,
    /// The configuration of each pack, read once before discovery. The order follows
    /// `languages`.
    prepared: Vec<Box<dyn PreparedPack>>,
    found: Discovery,
    extra_files: Vec<ExtraFile>,
    extra_diagnostics: Vec<Diagnostic>,
    extra_losses: Vec<InputLoss>,
    /// The roots that get a shard. A links-only run has none.
    shards: Vec<ProjectRelativePath>,
    /// The names of the roots that the packs gave. A links-only run indexes no shard, but it
    /// keeps the root names, so each root file has the same root as in a full run.
    roots: Vec<ProjectRelativePath>,
    aliases: Vec<DependencyAlias>,
    support_inputs: Vec<AnalysisInput>,
    store: SourceStore,
}

impl<'a> PreparedWorkspace<'a> {
    /// Prepare every pack that is enabled for `request.root`, discover the files, and capture
    /// the support inputs.
    ///
    /// A pack prepares before discovery, also a pack that finds no file. A malformed
    /// configuration fails here, before the run reads or writes any output.
    pub fn new(
        request: &IndexRequest,
        languages: &[&'a dyn LanguagePack],
    ) -> Result<Self, ScippyError> {
        let mut stages = StageLog::new();
        let mode = request.root_mode;
        // A pack that is not enabled for this project takes no part in the run.
        let languages: Vec<&'a dyn LanguagePack> = languages
            .iter()
            .copied()
            .filter(|p| p.enabled(&request.root))
            .collect();
        let prepared = prepare_packs(&languages, &request.root, mode)?;
        let routes: Vec<PackRoute> = languages
            .iter()
            .zip(&prepared)
            .map(|(p, prepared)| PackRoute {
                pack: *p,
                rules: prepared.walk_rules(),
                mode,
            })
            .collect();
        let routers: Vec<&dyn Router> = routes.iter().map(|r| r as &dyn Router).collect();
        let mut extra_files = Vec::new();
        let mut extra_diagnostics = Vec::new();
        let mut extra_losses = Vec::new();
        let mut shards = Vec::new();
        let mut roots: Vec<ProjectRelativePath> = Vec::new();
        let mut aliases = Vec::new();
        for pack in &prepared {
            // A project-root-only run reads no extra root, so it asks no pack for one.
            if mode.is_project_only() {
                continue;
            }
            let mark = stages.start();
            let extra = pack.extra_files();
            stages.add("extra_files", mark);
            extra_files.extend(extra.files);
            extra_diagnostics.extend(extra.diagnostics);
            extra_losses.extend(extra.losses);
            aliases.extend(extra.aliases);
            roots.extend(extra.shards.iter().cloned());
            // A links-only run indexes no root, so no pack with a binding engine gets a shard.
            if !mode.is_links_only() {
                shards.extend(extra.shards);
            }
        }
        let mark = stages.start();
        let found = project::discover(
            &request.root,
            &request.output,
            &routers,
            request.limits,
            &extra_files,
        )?;
        stages.add("discover", mark);

        // Hash the support files now, before any stage reads them. A file that changes during
        // the run then differs from its stored hash, and `check` reports it.
        let mark = stages.start();
        let prepared_refs: Vec<&dyn PreparedPack> = prepared.iter().map(|p| &**p).collect();
        let support_inputs = read_support_inputs(
            &found.root,
            &languages,
            &prepared_refs,
            &shards,
            &extra_files,
        );
        stages.add("support_inputs", mark);

        let store = SourceStore::new(
            &found.root,
            &found.files,
            request.limits.max_file_bytes,
            request.read_hook.clone(),
        );
        stages.print("prepare");
        Ok(Self {
            request: request.clone(),
            languages,
            prepared,
            found,
            extra_files,
            extra_diagnostics,
            extra_losses,
            shards,
            roots,
            aliases,
            support_inputs,
            store,
        })
    }

    /// The request that the workspace holds.
    pub fn request(&self) -> &IndexRequest {
        &self.request
    }
}

/// Analyze the workspace: index each pack and merge the results into one [`AnalysisResult`].
///
/// The result exists also when the run lost input. Strictness is a separate decision of the
/// caller. An error that prevents a meaningful result stays an error. `memo` is the resolve
/// memo of a [`Session`](crate::Session). A plain run passes `None`.
///
/// The function writes the trace file when the request names one. It writes no other output.
pub fn analyze(
    workspace: &PreparedWorkspace<'_>,
    memo: Option<&ResolveMemo>,
) -> Result<AnalysisResult, ScippyError> {
    let Collected { result, trace } = collect(workspace, memo)?;
    write_trace(&workspace.request, trace)?;
    Ok(result)
}

/// What a run gathers before it writes the trace.
struct Collected {
    result: AnalysisResult,
    /// The trace lines, when the request asks for a trace.
    trace: Vec<String>,
}

/// Index each pack of the workspace, and merge the results.
fn collect(
    workspace: &PreparedWorkspace<'_>,
    memo: Option<&ResolveMemo>,
) -> Result<Collected, ScippyError> {
    let mut capture = Capture::default();
    let mut stages = StageLog::new();
    // The memo reaches the stack-graphs path through the request.
    let with_memo;
    let request = match memo {
        Some(memo) => {
            with_memo = IndexRequest {
                memo: Some(memo.clone()),
                ..workspace.request.clone()
            };
            &with_memo
        }
        None => &workspace.request,
    };
    let mode = request.root_mode;
    let languages = &workspace.languages[..];
    let prepared: Vec<&dyn PreparedPack> = workspace.prepared.iter().map(|p| &**p).collect();
    let PreparedWorkspace {
        found,
        extra_files,
        extra_diagnostics,
        extra_losses,
        shards,
        roots,
        aliases,
        support_inputs,
        store,
        ..
    } = workspace;
    let cache = Arc::new(CacheGate::new(
        request.graph_cache.as_deref(),
        &request.root,
        request.graph_cache_timeout,
        request.graph_cache_max_bytes,
    ));
    let mut report = IndexReport {
        files_discovered: found.files_discovered,
        discovery_skipped: found.files_skipped,
        diagnostics: found.diagnostics.clone(),
        lost_files: found.lost.clone(),
        losses: found.losses.clone(),
        ..Default::default()
    };
    report.diagnostics.extend(extra_diagnostics.iter().cloned());
    report.losses.extend(extra_losses.iter().cloned());
    let mut documents: Vec<Document> = Vec::new();
    let mut stubs: Vec<Document> = Vec::new();
    let mut external_symbols: BTreeMap<SymbolId, SymbolInfo> = BTreeMap::new();
    let mut trace = Vec::new();

    // A native pack that no other kind of pack follows has no input from the packs before it. It
    // runs on one extra thread, beside the stack-graphs packs, when the run has two jobs or
    // more. It adds to its own report, trace, and capture. The run merges them after the other
    // packs, which is the order of a sequential run.
    let beside = packs_beside(languages, &found.files, request.jobs);
    let native_work = || {
        index_beside(
            languages,
            &beside,
            &found.root,
            &found.files,
            &found.all_files,
            store,
            request,
            &prepared,
        )
    };
    let packs_mark = stages.start();
    let (sequential, beside_out) = std::thread::scope(|scope| {
        let handle = if beside.is_empty() {
            None
        } else {
            std::thread::Builder::new()
                .name("scippy-native-pack".to_owned())
                .stack_size(crate::schedule::WORKER_STACK_BYTES)
                .spawn_scoped(scope, native_work)
                .ok()
        };
        let sequential = (|| -> Result<(), ScippyError> {
            for (index, pack) in languages.iter().enumerate() {
                if beside.contains(&index) && handle.is_some() {
                    continue;
                }
                let files: Vec<&FoundFile> =
                    found.files.iter().filter(|f| f.pack == index).collect();
                if files.is_empty() {
                    continue;
                }
                let Some(engine) = pack.engine() else {
                    skip_unsupported(&mut report, pack.id(), &files);
                    continue;
                };
                let mut run = PackRun {
                    pack: *pack,
                    prepared: prepared[index],
                    root: &found.root,
                    files: &files,
                    store,
                    request,
                    report: &mut report,
                    trace: &mut trace,
                    capture: Some(&mut capture),
                };
                let mark = stages.start();
                let indexed = match engine {
                    Engine::StackGraphs(analysis) => {
                        index_pack(&mut run, analysis, shards, extra_files, aliases, &cache)?
                    }
                    Engine::Native(native) => {
                        index_native_pack(&mut run, native, &found.all_files)?
                    }
                };
                stages.add(pack.id(), mark);
                documents.extend(indexed.documents);
                stubs.extend(indexed.stubs);
                external_symbols.extend(indexed.external_symbols);
            }
            Ok(())
        })();
        let wait = stages.start();
        let beside_out = match handle {
            Some(handle) => handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            // No thread started: the loop above ran these packs.
            None => Ok(BesideOut::default()),
        };
        stages.add("native_wait", wait);
        (sequential, beside_out)
    });
    stages.add("packs", packs_mark);
    // The first error in the order of the packs wins, as in a sequential run.
    sequential?;
    let beside_out = beside_out?;
    for (indexed, _) in beside_out.packs {
        documents.extend(indexed.documents);
        stubs.extend(indexed.stubs);
        external_symbols.extend(indexed.external_symbols);
    }
    report.absorb(beside_out.report);
    trace.extend(beside_out.trace);
    if let Some(other) = beside_out.capture {
        capture.absorb(other);
    }
    stages.merge(beside_out.stages);
    report.graph_cache_failures = cache.failures();
    let mark = stages.start();
    merge_stubs(&mut documents, stubs);
    stages.add("merge_stubs", mark);

    // The pack and the real path of each routed file.
    let routed: HashMap<String, (String, Option<String>)> = found
        .files
        .iter()
        .map(|f| {
            (
                f.path.as_str().to_owned(),
                (
                    languages[f.pack].id().to_owned(),
                    f.real.as_ref().map(|p| p.to_string_lossy().into_owned()),
                ),
            )
        })
        .collect();

    // A links-only run routes no root file to a binding pack. A link target of such a file is a
    // stub. The stub keeps the real path that it has in a full run, when a pack accepts the file.
    let link_targets: HashMap<String, String> = if mode.is_links_only() {
        extra_files
            .iter()
            .filter(|f| !routed.contains_key(f.path.as_str()))
            .filter(|f| {
                languages
                    .iter()
                    .any(|p| p.accepts(Path::new(f.path.as_str())))
            })
            .map(|f| {
                (
                    f.path.as_str().to_owned(),
                    f.real.to_string_lossy().into_owned(),
                )
            })
            .collect()
    } else {
        HashMap::new()
    };

    let identities: HashMap<String, IdentityFamily> = found
        .files
        .iter()
        .map(|f| {
            (
                f.path.as_str().to_owned(),
                languages[f.pack].identity_family(),
            )
        })
        .collect();

    let mark = stages.start();
    record_stale_files(&mut report, store, &documents);
    stages.add("stale_files", mark);
    let mark = stages.start();
    complete_lost_files(&mut report, &routed);
    stages.add("lost_files", mark);
    report.files_indexed = documents.len();
    report.occurrences = documents.iter().map(|d| d.occurrences.len()).sum();

    let context = RunContext {
        project_root: found.root.clone(),
        shards: {
            let mut names: Vec<String> = roots.iter().map(|s| s.as_str().to_owned()).collect();
            names.sort();
            names.dedup();
            names
        },
        options: format!(
            "input_limits={:?};resolve_limits={:?};package_name={:?};package_version={:?};project_root_only={};roots_links_only={}",
            request.limits,
            request.resolve_limits,
            request.package_name,
            request.package_version,
            mode.is_project_only(),
            mode.is_links_only()
        ),
        root_mode: mode,
        support_inputs: support_inputs.clone(),
        files: routed,
        link_targets,
        identities,
    };
    let external_symbols: Vec<SymbolInfo> = external_symbols.into_values().collect();
    let result = AnalysisResult::new(&documents, &external_symbols, capture, report, context);
    stages.print("run");
    Ok(Collected { result, trace })
}

/// What the native packs that run beside the others give back.
#[derive(Default)]
struct BesideOut {
    /// The index of each pack, with its position, in pack order.
    packs: Vec<(PackIndex, usize)>,
    report: IndexReport,
    trace: Vec<String>,
    capture: Option<Capture>,
    stages: StageLog,
}

/// The positions of the native packs that can run beside the stack-graphs packs.
///
/// A pack qualifies when it has files, it is native, and no pack with files and another kind of
/// engine follows it. Then no pack that adds to the shared report after it exists, so a merge
/// of its report after the others equals the order of a sequential run. A native pack reads
/// the project files and the file lists of the discovery. It reads nothing that another pack
/// makes. The list is empty with fewer than two jobs: that run stays sequential.
fn packs_beside(languages: &[&dyn LanguagePack], files: &[FoundFile], jobs: usize) -> Vec<usize> {
    if jobs < 2 {
        return Vec::new();
    }
    let has_files = |index: usize| files.iter().any(|f| f.pack == index);
    let is_native = |pack: &dyn LanguagePack| matches!(pack.engine(), Some(Engine::Native(_)));
    let last_other = (0..languages.len())
        .filter(|&i| has_files(i) && !is_native(languages[i]))
        .max();
    (0..languages.len())
        .filter(|&i| has_files(i) && is_native(languages[i]))
        .filter(|&i| last_other.is_none_or(|last| i > last))
        .collect()
}

/// Index the native packs of `beside`, one after the other, with a report of their own.
#[allow(clippy::too_many_arguments)]
fn index_beside(
    languages: &[&dyn LanguagePack],
    beside: &[usize],
    root: &std::path::Path,
    found_files: &[FoundFile],
    all_files: &[crate::language::ProjectFile],
    store: &SourceStore,
    request: &IndexRequest,
    prepared: &[&dyn PreparedPack],
) -> Result<BesideOut, ScippyError> {
    let mut out = BesideOut {
        capture: Some(Capture::default()),
        ..Default::default()
    };
    for &index in beside {
        let pack = languages[index];
        let Some(Engine::Native(native)) = pack.engine() else {
            continue;
        };
        let files: Vec<&FoundFile> = found_files.iter().filter(|f| f.pack == index).collect();
        let mut run = PackRun {
            pack,
            prepared: prepared[index],
            root,
            files: &files,
            store,
            request,
            report: &mut out.report,
            trace: &mut out.trace,
            capture: out.capture.as_mut(),
        };
        let mark = out.stages.start();
        let indexed = index_native_pack(&mut run, native, all_files)?;
        out.stages.add(pack.id(), mark);
        out.packs.push((indexed, index));
    }
    Ok(out)
}

/// Skip the files of a pack that has no engine, and say so.
fn skip_unsupported(report: &mut IndexReport, pack: &str, files: &[&FoundFile]) {
    report.files_skipped += files.len();
    for file in files {
        lose(report, &file.path, "unsupported-language");
    }
    report.diagnostics.push(Diagnostic {
        severity: Severity::Warning,
        stage: Stage::Discover,
        file: None,
        range: None,
        code: "unsupported-language",
        message: format!(
            "the {pack} pack does not support indexing yet: skipped {} file(s)",
            files.len()
        ),
    });
}

/// A stub defines a symbol in a file that another pack may own. Merge it into that document.
fn merge_stubs(documents: &mut Vec<Document>, stubs: Vec<Document>) {
    for stub in stubs {
        match documents.iter_mut().find(|d| d.path == stub.path) {
            Some(own) => {
                own.occurrences.extend(stub.occurrences);
                own.symbols.extend(stub.symbols);
            }
            None => documents.push(stub),
        }
    }
}

/// Check each indexed file against the disk once more. The run indexed the content that it
/// read first, so a file that changed since is stale, not lost. The facts stay.
fn record_stale_files(report: &mut IndexReport, store: &SourceStore, documents: &[Document]) {
    report.stale_files = store.stale(
        documents
            .iter()
            .filter(|d| !d.language.is_empty())
            .map(|d| d.path.as_str()),
    );
    for path in &report.stale_files {
        report.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Discover,
            file: Some(path.clone()),
            range: None,
            code: "stale-file",
            message: "the file on disk differs from the content that the run indexed".to_string(),
        });
    }
}

/// Complete the list of the lost files: one entry for each path, in the order of the paths.
fn complete_lost_files(
    report: &mut IndexReport,
    routed: &HashMap<String, (String, Option<String>)>,
) {
    for lost in &mut report.lost_files {
        if let Some((pack, real)) = routed.get(&lost.path) {
            lost.pack.get_or_insert_with(|| pack.clone());
            if lost.real_path.is_none() {
                lost.real_path = real.clone();
            }
        }
    }
    report.lost_files.sort_by(|a, b| a.path.cmp(&b.path));
    report.lost_files.dedup_by(|b, a| a.path == b.path);
}

/// Write the trace file, one sorted line for each reference, when the request asks for it.
fn write_trace(request: &IndexRequest, mut trace: Vec<String>) -> Result<(), ScippyError> {
    let Some(path) = &request.trace else {
        return Ok(());
    };
    trace.sort();
    let io = |source| ScippyError::Io {
        path: path.clone(),
        source,
    };
    let mut file = File::create(path).map_err(io)?;
    for line in trace {
        writeln!(file, "{line}").map_err(io)?;
    }
    Ok(())
}
