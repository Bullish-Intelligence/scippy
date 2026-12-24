//! The orchestration of one run: discover, index each pack, merge, and write.

use super::finish::lose;
use super::inputs::{ManifestTexts, SupportInputs, read_support_inputs};
use super::merge::{Merged, in_registry_order, merge_outputs};
use super::native::index_native_pack;
use super::stack::index_pack;
use super::{PackOutput, PackRoute, PackRun, Services, prepare_packs, run_limits};
use crate::IndexRequest;
use crate::bindings::ResolveMemo;
use crate::cache::CacheGate;
use crate::emit::Document;
use crate::error::ScippyError;
use crate::language::{DependencyAlias, Engine, LanguagePack, PreparedPack};
use crate::project::ExtraFile;
use crate::project::{self, Discovery, FoundFile, Router};
use crate::report::IndexReport;
use crate::result::AnalysisResult;
use crate::snapshot::{Capture, RunContext};
use crate::source::SourceStore;
use crate::stagelog::StageLog;
use scippy_model::{
    AnalysisInput, Diagnostic, IdentityFamily, InputLoss, LossReason, ProjectRelativePath,
    Severity, Stage,
};
use std::collections::HashMap;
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
    /// The bytes of the manifests, read once for the hash of `support_inputs`. The packs parse
    /// these bytes, so the hash always describes the parsed text.
    manifests: ManifestTexts,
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
        // The packs prepare once. The limits that they suggest apply here, so no caller needs a
        // second preparation to ask for them.
        let mut resolved = request.clone();
        resolved.limits = run_limits(request, &prepared);
        resolved.limit_overrides = None;
        let request = &resolved;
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
            let mut extra = pack.extra_files();
            stages.add("extra_files", mark);
            extra_losses.extend(extra.take_losses());
            extra_files.extend(extra.files);
            extra_diagnostics.extend(extra.diagnostics);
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
        let SupportInputs {
            inputs: support_inputs,
            manifests,
        } = read_support_inputs(
            &found.root,
            &languages,
            &prepared_refs,
            &shards,
            &extra_files,
            &found.all_files,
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
            manifests,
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
/// The function writes no output file. A run that names a trace file keeps the trace lines in
/// the result. [`AnalysisResult::write_trace`] writes them: call it after the strictness check
/// passes, so that a refused run writes no file. The graph cache and the stored memo are caches,
/// not output: a refused run can update them.
pub fn analyze(
    workspace: &PreparedWorkspace<'_>,
    memo: Option<&ResolveMemo>,
) -> Result<AnalysisResult, ScippyError> {
    let Collected { mut result, trace } = collect(workspace, memo)?;
    result.keep_trace(workspace.request.trace.clone(), trace);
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
    // The memo of a session reaches the stack-graphs path through the request.
    let with_session;
    let request = match memo {
        Some(memo) => {
            with_session = IndexRequest {
                memo: Some(memo.clone()),
                ..workspace.request.clone()
            };
            &with_session
        }
        None => &workspace.request,
    };
    // A run with a graph cache keeps the resolve memo in the cache file. It is the same memo
    // as the memo of a session, so the output does not change. The run makes it once, and the
    // packs share it through the request.
    let stored_memo = request
        .memo
        .is_none()
        .then(|| ResolveMemo::persistent_for(request))
        .flatten();
    let with_stored;
    let request = match &stored_memo {
        Some(memo) => {
            with_stored = IndexRequest {
                memo: Some(memo.clone()),
                ..request.clone()
            };
            &with_stored
        }
        None => request,
    };
    let services = Services {
        cache: Arc::new(CacheGate::new(
            request.graph_cache.as_deref(),
            &request.root,
            request.graph_cache_timeout,
            request.graph_cache_max_bytes,
        )),
        stored_memo,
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
        manifests,
        store,
        ..
    } = workspace;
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
    let mut trace = Vec::new();

    // The stack-graphs packs run one after another on this thread, under the memory budget. With
    // two jobs or more, the native packs run one after another on one extra thread beside them.
    // A native pack reads the project files and the file lists of the discovery. It reads nothing
    // that another pack makes. Each pack writes its own output. The run merges the outputs in
    // registry order, so the order of completion does not reach the result.
    let lane = Lane {
        languages,
        prepared: &prepared,
        found,
        shards,
        extra_files,
        aliases,
        manifests,
        store,
        request,
        services: &services,
    };
    let beside: Vec<usize> = if request.jobs < 2 {
        Vec::new()
    } else {
        (0..languages.len())
            .filter(|&i| lane.is_native(i) && lane.has_files(i))
            .collect()
    };
    let packs_mark = stages.start();
    let mut results: PackResults = Vec::new();
    std::thread::scope(|scope| {
        let handle = if beside.is_empty() {
            None
        } else {
            std::thread::Builder::new()
                .name("scippy-native-pack".to_owned())
                .stack_size(crate::schedule::WORKER_STACK_BYTES)
                .spawn_scoped(scope, || lane.run_packs(&beside))
                .ok()
        };
        // When no thread started, this thread runs the native packs too.
        let own: Vec<usize> = (0..languages.len())
            .filter(|i| handle.is_none() || !beside.contains(i))
            .collect();
        let (own_results, own_stages) = lane.run_packs(&own);
        stages.merge(own_stages);
        results.extend(own_results);
        let wait = stages.start();
        if let Some(handle) = handle {
            let (beside_results, beside_stages) = handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            stages.merge(beside_stages);
            results.extend(beside_results);
        }
        stages.add("native_wait", wait);
    });
    stages.add("packs", packs_mark);
    let outputs = in_registry_order(results)?;
    let mark = stages.start();
    let Merged {
        documents,
        external_symbols,
    } = merge_outputs(outputs, &mut report, &mut trace, &mut capture)?;
    stages.add("merge_outputs", mark);
    services.finish(&mut report);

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
    let result = AnalysisResult::new(&documents, &external_symbols, capture, report, context);
    stages.print("run");
    Ok(Collected { result, trace })
}

/// The result of each pack that ran, with the position of the pack.
pub(super) type PackResults = Vec<(usize, Result<PackOutput, ScippyError>)>;

/// The inputs that one run gives to each pack, and the services that the packs share.
struct Lane<'a> {
    languages: &'a [&'a dyn LanguagePack],
    prepared: &'a [&'a dyn PreparedPack],
    found: &'a Discovery,
    shards: &'a [ProjectRelativePath],
    extra_files: &'a [ExtraFile],
    aliases: &'a [DependencyAlias],
    manifests: &'a ManifestTexts,
    store: &'a SourceStore,
    request: &'a IndexRequest,
    services: &'a Services,
}

impl Lane<'_> {
    fn has_files(&self, index: usize) -> bool {
        self.found.files.iter().any(|f| f.pack == index)
    }

    fn is_native(&self, index: usize) -> bool {
        matches!(self.languages[index].engine(), Some(Engine::Native(_)))
    }

    /// Index the packs at `indexes`, one after the other, in the given order. Stop at the first
    /// error. Return the result of each pack that ran. A pack with no files gives no result.
    fn run_packs(&self, indexes: &[usize]) -> (PackResults, StageLog) {
        let mut stages = StageLog::new();
        let mut results = Vec::new();
        for &index in indexes {
            if !self.has_files(index) {
                continue;
            }
            let result = self.index_pack(index, &mut stages);
            let failed = result.is_err();
            results.push((index, result));
            if failed {
                break;
            }
        }
        (results, stages)
    }

    /// Index one pack. The output holds everything that the pack produced.
    fn index_pack(&self, index: usize, stages: &mut StageLog) -> Result<PackOutput, ScippyError> {
        let pack = self.languages[index];
        let files: Vec<&FoundFile> = self
            .found
            .files
            .iter()
            .filter(|f| f.pack == index)
            .collect();
        let Some(engine) = pack.engine() else {
            return Ok(skip_unsupported(pack.id(), &files));
        };
        let run = PackRun {
            pack,
            prepared: self.prepared[index],
            root: &self.found.root,
            files: &files,
            store: self.store,
            request: self.request,
        };
        let mark = stages.start();
        let output = match engine {
            Engine::StackGraphs(analysis) => index_pack(
                &run,
                analysis,
                self.shards,
                self.extra_files,
                self.aliases,
                self.manifests,
                &self.services.cache,
            ),
            Engine::Native(native) => index_native_pack(
                &run,
                native,
                &self.found.all_files,
                self.manifests,
                self.shards,
                self.aliases,
            ),
        };
        stages.add(pack.id(), mark);
        output
    }
}

impl Services {
    /// Add what the shared services counted to the report: the failures of the graph cache and
    /// the runs of the stored memo.
    fn finish(&self, report: &mut IndexReport) {
        report.graph_cache_failures = self.cache.failures();
        if let Some(memo) = &self.stored_memo {
            report.memo_runs.extend(memo.take_runs());
        }
    }
}

/// Skip the files of a pack that has no engine, and say so.
fn skip_unsupported(pack: &str, files: &[&FoundFile]) -> PackOutput {
    let mut output = PackOutput::default();
    let report = &mut output.report;
    report.files_skipped += files.len();
    for file in files {
        lose(report, &file.path, LossReason::UnsupportedLanguage);
    }
    report.diagnostics.push(Diagnostic {
        severity: Severity::Warning,
        stage: Stage::Discover,
        file: None,
        range: None,
        code: LossReason::UnsupportedLanguage.code(),
        message: format!(
            "the {pack} pack does not support indexing yet: skipped {} file(s)",
            files.len()
        ),
    });
    output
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
