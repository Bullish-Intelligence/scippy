//! The stack-graphs pack path: shards, binding engines, reconcile, and identities.

use super::finish::{Finisher, is_method, mark_unions, order_by_mro, record_inheritance};
use super::identities::{anonymous_scope, assign_identities, declare_external, identity_builder};
use super::inputs::read_manifests;
use super::load::load_file;
use super::memory::{MemoryMeter, shard_estimate};
use super::parallel::load_parallel;
use super::shard::{dependency_closure, shard_groups, shard_of};
use super::stagelog::StageLog;
use super::{Doc, PackIndex, PackRun};
mod reuse;
use crate::IndexRequest;
use crate::bindings::{BindingEngine, CompiledRules, RawBinding, ResolveMemo};
use crate::cache::CacheGate;
use crate::error::ScippyError;
use crate::extract::{Extractor, SourceAnchor};
use crate::identity::{IdentityBuilder, SymbolId};
use crate::inherit::Inheritance;
use crate::language::{
    Analysis, DeclKind, DependencyAlias, ExtraFile, InputProblem, LanguagePack, ProjectModel, Scope,
};
use crate::loss::InputLoss;
use crate::project::{FoundFile, ProjectRelativePath};
use crate::reconcile::{DeclarationIndex, Reconciled, Targeting, reconcile};
use crate::report::{Diagnostic, IndexReport, Severity, Stage};
use crate::schedule;
use crate::source::SourceStore;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

pub(super) fn index_pack(
    run: &mut PackRun,
    analysis: &dyn Analysis,
    shards: &[ProjectRelativePath],
    extra_files: &[ExtraFile],
    aliases: &[DependencyAlias],
    cache: &Arc<CacheGate>,
) -> Result<PackIndex, ScippyError> {
    let PackRun {
        pack,
        prepared,
        root,
        files,
        store,
        request,
        ..
    } = *run;
    // A run with a graph cache keeps the resolve memo in the cache file. It is the same memo
    // as the memo of a session, so the output does not change.
    let stored_memo = request
        .memo
        .is_none()
        .then(|| ResolveMemo::persistent_for(request))
        .flatten();
    let with_memo;
    let request = match &stored_memo {
        Some(memo) => {
            with_memo = IndexRequest {
                memo: Some(memo.clone()),
                ..request.clone()
            };
            &with_memo
        }
        None => request,
    };
    let paths: Vec<ProjectRelativePath> = files.iter().map(|f| f.path.clone()).collect();
    let (manifests, problems) = analysis
        .manifest_name()
        .map(|name| read_manifests(root, name, shards, extra_files, aliases))
        .unwrap_or_default();
    for InputProblem { diagnostic, loss } in problems
        .into_iter()
        .chain(analysis.input_problems(root, &paths, &manifests))
    {
        run.report.diagnostics.push(diagnostic);
        run.report.losses.push(loss);
    }
    let model = analysis.project_model(root, &paths, &manifests);
    // One extractor for each dialect. The first one is the primary dialect.
    let mut extractors = vec![Extractor::new(pack.id(), analysis, analysis.grammar(), "")?];
    for dialect in analysis.extra_dialects() {
        extractors.push(Extractor::new(
            pack.id(),
            analysis,
            dialect.grammar,
            dialect.query,
        )?);
    }
    // Stages B to D, one shard at a time or several at once. Each shard gets a binding engine
    // of its own, and the engine resolves the references of the shard. A worker frees the engine
    // before it takes the next shard. The engine never leaves its worker. Each worker compiles
    // the rules once and shares them across its shards. The scheduler admits a shard only when
    // the estimates of the running shards stay under the memory budget.
    // The pipeline merges the results in shard order, so the output does not depend on the
    // number of workers.
    let groups = shard_groups(files, shards);
    let members: HashMap<&str, &[usize]> = groups
        .iter()
        .filter_map(|(shard, group)| shard.map(|s| (s, &group[..])))
        .collect();
    // Reuse needs the graph cache file, which holds the saved outputs. A hit would skip the
    // resolution that fills the memo of a `Session`, so a run with a session memo indexes every
    // root. A stored memo needs no fill on a hit: its row stays valid, and a later miss checks it.
    let reuse_roots = request.reuse_unchanged_roots
        && request.graph_cache.is_some()
        && request
            .memo
            .as_ref()
            .is_none_or(|memo| memo.is_persistent());
    let context = ShardContext {
        pack,
        analysis,
        extractors: &extractors,
        model: &*model,
        root,
        store,
        files,
        paths: &paths,
        shards,
        members: &members,
        request,
        cache,
        reuse: reuse_roots.then(|| {
            reuse::Plan::new(
                pack,
                prepared,
                analysis,
                request,
                root,
                shards,
                extra_files,
                &paths,
                cache.root(),
                cache.exe(),
            )
        }),
        resolve_threads: request
            .resolve_threads
            .unwrap_or_else(|| schedule::default_shard_threads(request.jobs, groups.len())),
        build_threads: request
            .build_threads
            .unwrap_or_else(|| schedule::default_shard_threads(request.jobs, groups.len())),
    };
    let jobs: Vec<(u64, usize)> = groups
        .iter()
        .enumerate()
        .map(|(n, (shard, group))| (context.estimate(*shard, group), n))
        .collect();
    let log = std::env::var_os("SCIPPY_SHARD_LOG").is_some();
    if log {
        eprintln!(
            "shard log: the memory figures are resident memory of the whole process; \
             they are exact for one shard only with --jobs 1"
        );
    }
    let results = schedule::run_ordered(
        jobs,
        request.jobs,
        request.memory_budget,
        || None::<CompiledRules>,
        |compiled, estimate, n| {
            let (shard, group) = &groups[n];
            let rules = match compiled {
                Some(rules) => rules,
                None => compiled.insert(CompiledRules::new(pack.id(), analysis)?),
            };
            let meter = log.then(MemoryMeter::start);
            let out = index_shard(&context, rules, *shard, group);
            if let Some(meter) = meter {
                let (start, peak) = meter.finish();
                eprintln!(
                    "shard {} files {} estimate {} start_rss_kib {} peak_rss_kib {}",
                    shard.unwrap_or("."),
                    group.len(),
                    estimate,
                    start,
                    peak
                );
            }
            out
        },
    );
    if let Some(memo) = &stored_memo {
        run.report.memo_runs.extend(memo.take_runs());
    }
    run.report.graph_cache_enabled = request.graph_cache.is_some();
    run.report.root_reuse_enabled = reuse_roots;
    let mut stages = StageLog::new();
    let mark = stages.start();
    let (mut docs, mut by_document) = merge_shard_outputs(results, run.report)?;
    stages.add("merge_shards", mark);
    // Stage F: assign identities.
    let package = model
        .package()
        .unwrap_or_else(|| analysis.default_package());
    let mut builder = identity_builder(request, package);
    let mut index = DeclarationIndex::default();
    let mark = stages.start();
    declare_documents(&mut docs, &*model, &mut builder, run.report, &mut index)?;
    stages.add("identities", mark);

    // The declarations of external assets, such as the builtins.
    let mark = stages.start();
    let externals = declare_external(&extractors[0], analysis, &*model, run.report, &mut index);
    stages.add("externals", mark);

    // A binding name takes the target of its reference. It joins as a module-like binding.
    let mark = stages.start();
    bind_aliases(&docs, &by_document, &mut index);
    stages.add("aliases", mark);

    // Stage E: reconcile.
    let mut out = Vec::with_capacity(docs.len());
    let mut inheritance = Inheritance::new(analysis.hierarchy_failure());
    // The document that defines each method that can override another.
    let mut method_documents: BTreeMap<SymbolId, usize> = BTreeMap::new();
    // The file and the name span of each class, for the hierarchy diagnostics.
    let mut class_sites: BTreeMap<SymbolId, (String, (u32, u32))> = BTreeMap::new();
    let mut finisher = Finisher::new(pack.scip_language().to_string(), false, &externals);
    // The classes of every document must be known before a union can be told from other
    // ambiguity, so the documents wait here between the two loops.
    let mut staged: Vec<(Doc, Vec<Reconciled>)> = Vec::with_capacity(docs.len());
    for doc in docs {
        let mark = stages.start();
        let bindings = by_document.remove(&doc.path).unwrap_or_default();
        let members: HashSet<(u32, u32)> = doc.facts.members.iter().copied().collect();
        let keywords: HashSet<(u32, u32)> = doc.facts.keywords.iter().copied().collect();
        let containers = doc
            .facts
            .declarations
            .iter()
            .filter(|f| f.kind.is_container())
            .map(|f| {
                let scope = Scope {
                    kind: f.kind,
                    name: f.name.clone(),
                };
                (f.extent, scope)
            })
            .chain(
                doc.facts
                    .scopes
                    .iter()
                    .map(|&extent| (extent, anonymous_scope(extent))),
            )
            .collect();
        let targeting = Targeting::new(&*model, containers);
        stages.add("reconcile_setup", mark);
        let mark = stages.start();
        let reconciled = reconcile(&index, bindings, &members, &keywords, &targeting);
        stages.add("reconcile", mark);
        let mark = stages.start();
        record_inheritance(
            &doc,
            &reconciled,
            &mut inheritance,
            run.capture.as_deref_mut(),
        );
        for d in doc.declared.iter().filter(|d| is_method(d)) {
            method_documents.insert(d.symbol.clone(), staged.len());
        }
        for d in doc.declared.iter().filter(|d| d.fact.kind.is_class_like()) {
            class_sites.entry(d.symbol.clone()).or_insert_with(|| {
                (
                    doc.path.as_str().to_owned(),
                    (d.fact.anchor.start_byte, d.fact.anchor.end_byte),
                )
            });
        }
        staged.push((doc, reconciled));
        stages.add("inheritance_record", mark);
    }
    // A class that has no C3 order gets a diagnostic, and no order: see `HierarchyFailure`.
    for class in inheritance.unordered() {
        let (file, range) = class_sites
            .get(&class)
            .map_or((None, None), |(file, range)| {
                (Some(file.clone()), Some(*range))
            });
        run.report.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            stage: Stage::Reconcile,
            file,
            range,
            code: "hierarchy-inconsistent",
            message:
                "no consistent method resolution order: the supertypes of the class conflict, \
                      or they form a cycle. The index chooses no order, so a member reference that \
                      needs it keeps its graph target or stays ambiguous"
                    .to_string(),
        });
    }
    for (doc, mut reconciled) in staged {
        let mark = stages.start();
        order_by_mro(&doc, &mut reconciled, &inheritance, &externals);
        stages.add("order_by_mro", mark);
        let mark = stages.start();
        mark_unions(&mut reconciled, &inheritance);
        stages.add("mark_unions", mark);
        let mark = stages.start();
        finisher.account(run, &doc, &reconciled);
        stages.add("account", mark);
        let mark = stages.start();
        out.push(finisher.build(doc, &reconciled, false));
        stages.add("build_document", mark);
    }
    let mark = stages.start();
    // Stage G: an override method implements the method that it shadows.
    for (method, bases) in inheritance.overrides() {
        let Some(&at) = method_documents.get(&method) else {
            continue;
        };
        let symbols = &mut out[at].symbols;
        if let Ok(i) = symbols.binary_search_by(|s| s.symbol.cmp(&method)) {
            symbols[i].implements = bases.into_iter().collect();
        }
    }
    stages.add("overrides", mark);
    stages.print(pack.id());
    Ok(PackIndex {
        documents: out,
        stubs: Vec::new(),
        external_symbols: finisher.into_referenced(),
    })
}

/// The raw bindings of the references of each document.
type Bindings = BTreeMap<ProjectRelativePath, Vec<RawBinding>>;

/// Merge the outputs of the shards into the report. Return the documents in the order of the
/// walk, and the raw bindings of each document.
fn merge_shard_outputs(
    results: Vec<Result<ShardOutput, ScippyError>>,
    report: &mut IndexReport,
) -> Result<(Vec<Doc>, Bindings), ScippyError> {
    let mut docs: Vec<(usize, Doc)> = Vec::new();
    let mut by_document: Bindings = BTreeMap::new();
    for result in results {
        let out = result?;
        report.files_skipped += out.report.files_skipped;
        report.files_shadowed += out.report.files_shadowed;
        report.lost_files.extend(out.report.lost_files);
        report.losses.extend(out.report.losses);
        report.graph_cache_hits += out.report.graph_cache_hits;
        report.graph_cache_misses += out.report.graph_cache_misses;
        report.search_work.merge(&out.report.search_work);
        report.root_reuse.extend(out.report.root_reuse);
        report.diagnostics.extend(out.report.diagnostics);
        docs.extend(out.docs);
        for binding in out.bindings {
            by_document
                .entry(binding.reference.path.clone())
                .or_default()
                .push(binding);
        }
    }
    // The later stages see the documents in the order of the walk.
    docs.sort_by_key(|(at, _)| *at);
    let docs = docs.into_iter().map(|(_, doc)| doc).collect();
    Ok((docs, by_document))
}

/// Stage F: give each declaration its symbol, and add it to the declaration index.
fn declare_documents(
    docs: &mut [Doc],
    model: &dyn ProjectModel,
    builder: &mut IdentityBuilder,
    report: &mut IndexReport,
    index: &mut DeclarationIndex,
) -> Result<(), ScippyError> {
    for doc in docs {
        doc.declared = assign_identities(model, builder, doc)?;
        report.declarations += doc.declared.len();
        for d in &doc.declared {
            let extra = d
                .fact
                .extra_anchors
                .iter()
                .map(|&(start, end)| SourceAnchor {
                    path: d.fact.anchor.path.clone(),
                    start_byte: start,
                    end_byte: end,
                });
            for anchor in std::iter::once(d.fact.anchor.clone()).chain(extra) {
                index.insert_scoped(
                    anchor,
                    d.symbol.clone(),
                    d.scopes.clone(),
                    d.declaration.clone(),
                );
            }
        }
    }
    Ok(())
}

/// A binding name takes the target of its reference. It joins as a module-like binding.
fn bind_aliases(docs: &[Doc], by_document: &Bindings, index: &mut DeclarationIndex) {
    for doc in docs {
        let Some(bindings) = by_document.get(&doc.path) else {
            continue;
        };
        for &(name, target) in &doc.facts.aliases {
            let symbols: BTreeSet<&SymbolId> = bindings
                .iter()
                .filter(|b| {
                    b.bound.is_none() && (b.reference.start_byte, b.reference.end_byte) == target
                })
                .flat_map(|b| b.ends.iter())
                .filter_map(|end| end.place.as_ref())
                .filter_map(|place| index.get(place))
                .filter(|symbol| !symbol.is_local())
                .collect();
            if let [symbol] = symbols.into_iter().collect::<Vec<_>>()[..] {
                let anchor = SourceAnchor {
                    path: doc.path.clone(),
                    start_byte: name.0,
                    end_byte: name.1,
                };
                let text = doc.source.get(name.0 as usize..name.1 as usize);
                let binding = Scope {
                    kind: DeclKind::Module,
                    name: text.unwrap_or_default().to_string(),
                };
                let symbol = symbol.clone();
                index.insert_scoped(anchor, symbol, Vec::new(), binding);
            }
        }
    }
}

/// What one shard gives back.
pub(super) struct ShardOutput {
    docs: Vec<(usize, Doc)>,
    bindings: Vec<RawBinding>,
    /// The files that the shard skipped and the diagnostics of the shard.
    report: IndexReport,
}

/// What every shard reads. It is shared by all workers.
pub(super) struct ShardContext<'a> {
    pack: &'a dyn LanguagePack,
    pub(super) analysis: &'a dyn Analysis,
    pub(super) extractors: &'a [Extractor],
    pub(super) model: &'a dyn ProjectModel,
    root: &'a Path,
    /// The content of every file. A shard never reads a file from disk.
    pub(super) store: &'a SourceStore,
    pub(super) files: &'a [&'a FoundFile],
    paths: &'a [ProjectRelativePath],
    shards: &'a [ProjectRelativePath],
    members: &'a HashMap<&'a str, &'a [usize]>,
    request: &'a IndexRequest,
    /// The state of the graph cache for the whole run.
    cache: &'a Arc<CacheGate>,
    /// The inputs of the shard fingerprints, when the run reuses the output of unchanged shards.
    reuse: Option<reuse::Plan>,
    /// The number of threads that resolve the references of one shard.
    resolve_threads: usize,
    /// The number of threads that build the graphs of the files of one shard.
    build_threads: usize,
}

impl ShardContext<'_> {
    fn estimate(&self, shard: Option<&str>, group: &[usize]) -> u64 {
        let size = |at: usize| {
            std::fs::metadata(self.files[at].disk_path(self.root))
                .map_or(0, |m| m.len().min(self.request.limits.max_file_bytes))
        };
        let mut bytes: u64 = group.iter().map(|&at| size(at)).sum();
        let mut loaded = group.len();
        for dependency in dependency_closure(self.model, shard.unwrap_or_default(), self.members) {
            for &at in self.members[dependency.as_str()] {
                if self.model.provides(&self.files[at].path) {
                    bytes += size(at);
                    loaded += 1;
                }
            }
        }
        // The shard builds with no more threads than it has files.
        shard_estimate(bytes, self.build_threads.min(loaded))
    }
}

/// Stages B to D for one shard. When the run reuses unchanged shards, take the saved output if
/// the fingerprint of the shard matches. Else build the graphs, resolve the references, and save
/// the output.
pub(super) fn index_shard(
    cx: &ShardContext,
    compiled: &CompiledRules,
    shard: Option<&str>,
    group: &[usize],
) -> Result<ShardOutput, ScippyError> {
    if cx.reuse.is_none() {
        return build_shard(cx, compiled, shard, group);
    }
    match reuse::find(cx, shard, group) {
        reuse::Found::Hit(mut out) => {
            reuse::record(&mut out.report, shard, true);
            Ok(*out)
        }
        found => {
            let mut out = build_shard(cx, compiled, shard, group)?;
            if let reuse::Found::Miss(key) = &found {
                reuse::save(cx, key, group, &out);
            }
            reuse::record(&mut out.report, shard, false);
            Ok(out)
        }
    }
}

/// Stages B to D for one shard: build the graphs, then resolve the references.
fn build_shard(
    cx: &ShardContext,
    compiled: &CompiledRules,
    shard: Option<&str>,
    group: &[usize],
) -> Result<ShardOutput, ScippyError> {
    let mut report = IndexReport::default();
    let mut engine = BindingEngine::new(cx.pack.id(), cx.analysis, compiled, cx.cache)?;
    if let Some(memo) = &cx.request.memo
        && (!memo.is_persistent() || engine.cache_is_on())
    {
        engine.record_for_memo(cx.analysis);
    }
    // The files of the shard come first, then the code that the shard imports from other shards.
    // The engine reads that code to resolve the references of the shard. The shard that owns
    // the code indexes it.
    let mut jobs: Vec<(usize, bool)> = group.iter().map(|&at| (at, true)).collect();
    for dependency in dependency_closure(cx.model, shard.unwrap_or_default(), cx.members) {
        for &at in cx.members[dependency.as_str()] {
            if cx.model.provides(&cx.files[at].path) {
                jobs.push((at, false));
            }
        }
    }
    let docs = if cx.build_threads > 1 && jobs.len() > 1 {
        load_parallel(
            cx,
            compiled,
            &mut engine,
            &jobs,
            cx.build_threads,
            &mut report,
        )
    } else {
        load_serial(cx, &mut engine, &jobs, &mut report)
    };
    // The support files of the shard, such as `tsconfig.json`. An analyzer is not `Send`,
    // so the worker makes its own.
    let sources: Vec<ProjectRelativePath> = docs.iter().map(|(_, d)| d.path.clone()).collect();
    for support in cx.analysis.support_files(cx.root, cx.paths) {
        if shard_of(&support.path, cx.shards) != shard {
            continue;
        }
        if let Err(failure) = engine.add_support_file(&support, &sources) {
            report
                .losses
                .push(InputLoss::at(support.path.clone(), "support-file-error"));
            report.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                stage: Stage::Bind,
                file: Some(support.path.as_str().to_string()),
                range: None,
                code: "support-file-error",
                message: format!("ignored: {}", failure.message),
            });
        }
    }
    report.graph_cache_hits = engine.cache_hits;
    report.graph_cache_misses = engine.cache_misses;
    let (bindings, search_work) = match &cx.request.memo {
        Some(memo) => engine.resolve_memo(
            cx.request.resolve_limits,
            cx.resolve_threads,
            memo,
            cx.root,
            shard,
        ),
        None => engine.resolve(cx.request.resolve_limits, cx.resolve_threads),
    };
    report.search_work = search_work;
    Ok(ShardOutput {
        docs,
        bindings,
        report,
    })
}

/// Load the files one after the other on this thread.
fn load_serial(
    cx: &ShardContext,
    engine: &mut BindingEngine,
    jobs: &[(usize, bool)],
    report: &mut IndexReport,
) -> Vec<(usize, Doc)> {
    let mut docs = Vec::new();
    for &(at, resolve) in jobs {
        let mut scratch = IndexReport::default();
        let target = if resolve { &mut *report } else { &mut scratch };
        if let Some(doc) = load_file(
            cx.analysis,
            cx.extractors,
            cx.model,
            engine,
            cx.store,
            cx.files[at],
            target,
            resolve,
        ) && resolve
        {
            docs.push((at, doc));
        }
    }
    docs
}
