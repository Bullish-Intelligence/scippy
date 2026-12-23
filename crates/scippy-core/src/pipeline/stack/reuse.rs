//! Reuse the saved output of an unchanged shard.
//!
//! A shard is the unit of work for one root. Its output is its documents (the facts) and its raw
//! bindings. The output is a pure function of the inputs that the fingerprint below covers. The
//! graph cache file holds the saved output, keyed by the fingerprint. A hit skips the load, the
//! parse, the graph build, and the resolution of the shard. The stages that run over all
//! documents after the merge still run: identities, aliases, reconcile, inheritance, and the
//! rest.
//!
//! A wrong reuse is worse than a miss, so the fingerprint covers every value that can change
//! the output of the shard. It does not cover the raw inputs of the project model. The model
//! reads all manifests and all paths. A shard sees them only through the values below, so the
//! fingerprint hashes those values:
//! - the executable, the pack, and the pack key of the graph cache;
//! - the binding rules, the queries, and the dialects;
//! - every option that changes the output: the input limits, the resolve limits, the package
//!   name and version, and the root mode;
//! - the canonical project root;
//! - the support inputs of the pack, and the support files of the shard;
//! - the name of the shard, and its dependency closure: the shards with files that the shard
//!   loads, in load order. The closure holds the dependency edges after the model has settled
//!   aliases and name collisions;
//! - for each file of the shard, and for each file that the shard loads from its closure: the
//!   virtual path, the real path, the dialect, the resolver globals, the shadowing file, and the
//!   content hash. A file of the closure that the model does not provide has no entry, because
//!   the shard does not load it.
//!
//! So a file added or deleted in an unrelated root, a manifest change in an unrelated root, and
//! a new root that no dependency of the shard names leave the fingerprint equal. The
//! `ProjectModel` contract makes this safe: a pack reads a manifest only to build its model.

use super::{ShardContext, ShardOutput};
use crate::IndexRequest;
use crate::bindings::RawBinding;
use crate::cache::{decode_value, encode_value};
use crate::extract::Facts;
use crate::language::{Analysis, LanguagePack, PreparedPack};
use crate::pipeline::Doc;
use crate::pipeline::inputs::read_pack_inputs;
use crate::pipeline::shard::{dependency_closure, shard_of};
use crate::project::ExtraFile;
use crate::report::{IndexReport, RootReuse};
use scippy_model::{
    Diagnostic, InputLoss, LossReason, LossScope, LostFile, ProjectRelativePath, SearchWork,
    Severity, Stage,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// What every shard of a pack shares for its fingerprint.
pub(super) struct Plan {
    /// The hash of the inputs that all shards share. `None` when the run cannot build a
    /// complete fingerprint: the pack gives no key, or the executable cannot be hashed.
    common: Option<Sha256>,
    /// The path and the content hash of each support file, by the shard that holds it.
    support: BTreeMap<Option<String>, Vec<(String, String)>>,
}

/// Add one field to a hash. The label and the length make the encoding unambiguous.
fn put(hash: &mut Sha256, label: &str, value: impl AsRef<[u8]>) {
    let value = value.as_ref();
    hash.update((label.len() as u64).to_le_bytes());
    hash.update(label.as_bytes());
    hash.update((value.len() as u64).to_le_bytes());
    hash.update(value);
}

impl Plan {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        pack: &dyn LanguagePack,
        prepared: &dyn PreparedPack,
        analysis: &dyn Analysis,
        request: &IndexRequest,
        root: &Path,
        shards: &[ProjectRelativePath],
        extra_files: &[ExtraFile],
        paths: &[ProjectRelativePath],
        cache_root: &str,
        exe: Result<&'static str, String>,
    ) -> Self {
        let mut support: BTreeMap<Option<String>, Vec<(String, String)>> = BTreeMap::new();
        for file in analysis.support_files(root, paths) {
            let shard = shard_of(&file.path, shards).map(str::to_owned);
            let sum = format!("{:x}", Sha256::digest(file.source.as_bytes()));
            support
                .entry(shard)
                .or_default()
                .push((file.path.as_str().to_owned(), sum));
        }
        let common = match (exe, analysis.graph_cache_key()) {
            (Ok(exe), Some(pack_key)) => {
                let mut h = Sha256::new();
                put(&mut h, "tag", "scippy-shard-output-v2");
                put(&mut h, "exe", exe);
                put(&mut h, "pack", pack.id());
                put(&mut h, "pack-key", pack_key);
                let rules = analysis.binding_rules();
                put(&mut h, "tsg", rules.tsg_source);
                put(
                    &mut h,
                    "shadow",
                    [u8::from(rules.shadow_aware_similar_paths)],
                );
                for asset in rules.external_assets() {
                    put(&mut h, "asset-name", &asset.name);
                    put(&mut h, "asset-source", asset.source);
                    put(&mut h, "asset-globals", format!("{:?}", asset.globals));
                }
                put(&mut h, "query", analysis.extraction_spec().query);
                for dialect in analysis.extra_dialects() {
                    put(&mut h, "dialect-tsg", dialect.tsg_source);
                    put(&mut h, "dialect-query", dialect.query);
                }
                put(&mut h, "limits", format!("{:?}", request.limits));
                put(
                    &mut h,
                    "resolve-limits",
                    format!("{:?}", request.resolve_limits),
                );
                put(
                    &mut h,
                    "package",
                    format!("{:?}/{:?}", request.package_name, request.package_version),
                );
                put(
                    &mut h,
                    "project-root-only",
                    [u8::from(request.root_mode.is_project_only())],
                );
                put(&mut h, "root", cache_root);
                for input in read_pack_inputs(root, &[pack], &[prepared], shards, extra_files) {
                    put(&mut h, "input-path", &input.path);
                    put(&mut h, "input-real", format!("{:?}", input.real_path));
                    put(&mut h, "input-sha", format!("{:?}", input.sha256));
                }
                Some(h)
            }
            _ => None,
        };
        Self { common, support }
    }
}

/// Where the saved output of one shard lives.
pub(super) struct Key {
    key: String,
    owner: String,
}

/// What a lookup found.
pub(super) enum Found {
    /// The saved output of the shard.
    Hit(Box<ShardOutput>),
    /// No saved output. The run indexes the shard, then saves the output under the key.
    Miss(Key),
    /// The run cannot save or read an output: no fingerprint, or the cache is off.
    Off,
}

/// The hash of everything that the output of a shard depends on, or `None`.
fn fingerprint(cx: &ShardContext, shard: Option<&str>, group: &[usize]) -> Option<String> {
    let plan = cx.reuse.as_ref()?;
    let mut h = plan.common.clone()?;
    put(&mut h, "shard", shard.unwrap_or("."));
    for &at in group {
        file_entry(cx, &mut h, at, true);
    }
    for dependency in dependency_closure(cx.model, shard.unwrap_or_default(), cx.members) {
        put(&mut h, "dependency", &dependency);
        for &at in cx.members[dependency.as_str()] {
            file_entry(cx, &mut h, at, false);
        }
    }
    let key = shard.map(str::to_owned);
    for (path, sum) in plan.support.get(&key).into_iter().flatten() {
        put(&mut h, "support-path", path);
        put(&mut h, "support-sha", sum);
    }
    Some(format!("{:x}", h.finalize()))
}

/// Add one file of the shard, or of a dependency shard, to the hash. A file of a dependency
/// matters only when the model says that the dependency provides it, as the shard loads only
/// those. A file that the shard does not load has no entry.
fn file_entry(cx: &ShardContext, h: &mut Sha256, at: usize, own: bool) {
    let file = cx.files[at];
    if !own && !cx.model.provides(&file.path) {
        return;
    }
    put(h, "file", file.path.as_str());
    put(h, "own", [u8::from(own)]);
    put(
        h,
        "real",
        file.real
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    put(
        h,
        "dialect",
        cx.analysis.dialect_of(&file.path).to_le_bytes(),
    );
    put(
        h,
        "globals",
        format!("{:?}", cx.model.resolver_globals(&file.path)),
    );
    put(
        h,
        "shadowed-by",
        format!("{:?}", cx.model.shadowed_by(&file.path)),
    );
    match cx.store.get(file) {
        Ok(stored) => put(h, "sha", &stored.sha256),
        Err((code, message)) => put(h, "unreadable", format!("{code}: {message}")),
    }
}

/// Look for the saved output of a shard.
pub(super) fn find(cx: &ShardContext, shard: Option<&str>, group: &[usize]) -> Found {
    let Some(key) = fingerprint(cx, shard, group) else {
        return Found::Off;
    };
    let Some(cache) = cx.cache.open() else {
        return Found::Off;
    };
    let owner = {
        let input = format!(
            "shard-owner\0{}\0{}\0{}",
            cx.cache.root(),
            cx.pack.id(),
            shard.unwrap_or(".")
        );
        format!("{:x}", Sha256::digest(input))
    };
    let miss = Key {
        key: key.clone(),
        owner,
    };
    match cache.get_raw(&key) {
        Ok(Some(bytes)) => {
            // A row that does not decode, or does not fit the files, is a miss.
            let restored = decode_value::<Saved>(&bytes)
                .ok()
                .and_then(|saved| restore(cx, group, saved));
            match restored {
                Some(out) => Found::Hit(Box::new(out)),
                None => Found::Miss(miss),
            }
        }
        Ok(None) => Found::Miss(miss),
        Err(error) => {
            cx.cache.fail(&error);
            Found::Off
        }
    }
}

/// Save the output of a shard that the run indexed.
pub(super) fn save(cx: &ShardContext, key: &Key, group: &[usize], out: &ShardOutput) {
    let Some(saved) = Saved::of(group, out) else {
        return;
    };
    let result = encode_value(&saved).and_then(|bytes| {
        let cache = cx.cache.open().ok_or("the cache is off")?;
        cache.put_raw(&key.key, &key.owner, bytes)
    });
    if let Err(error) = result {
        cx.cache.fail(&error);
    }
}

/// Record the outcome of one shard in its report.
pub(super) fn record(report: &mut IndexReport, shard: Option<&str>, reused: bool) {
    report.root_reuse.push(RootReuse {
        shard: shard.unwrap_or(".").to_owned(),
        reused,
    });
}

/// The saved output of a shard.
#[derive(bincode::Encode, bincode::Decode)]
struct Saved {
    /// The position of the file in the group of the shard, and its facts. A position, not an
    /// index into the files of the pack, because that index moves when another shard changes.
    docs: Vec<(u64, SavedDoc)>,
    bindings: Vec<RawBinding>,
    files_skipped: u64,
    files_shadowed: u64,
    lost_files: Vec<SavedLost>,
    losses: Vec<SavedLoss>,
    diagnostics: Vec<SavedDiagnostic>,
    search_work: SearchWork,
}

#[derive(bincode::Encode, bincode::Decode)]
struct SavedDoc {
    path: ProjectRelativePath,
    facts: Facts,
}

#[derive(bincode::Encode, bincode::Decode)]
struct SavedLost {
    path: String,
    pack: Option<String>,
    real_path: Option<String>,
    reason: String,
    sha256: Option<String>,
}

/// A loss. A `None` path is a loss of the whole run.
#[derive(bincode::Encode, bincode::Decode)]
struct SavedLoss {
    path: Option<ProjectRelativePath>,
    reason: String,
}

#[derive(bincode::Encode, bincode::Decode)]
struct SavedDiagnostic {
    severity: Severity,
    stage: Stage,
    file: Option<String>,
    range: Option<(u32, u32)>,
    code: String,
    message: String,
}

/// A code is a `&'static str`. Give a stored code back its static string.
fn intern(text: &str) -> &'static str {
    static CODES: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
    let mut codes = CODES
        .get_or_init(Mutex::default)
        .lock()
        .expect("the code table lock");
    if let Some(&known) = codes.get(text) {
        return known;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    codes.insert(leaked);
    leaked
}

impl Saved {
    fn of(group: &[usize], out: &ShardOutput) -> Option<Self> {
        let place: HashMap<usize, u64> = group
            .iter()
            .enumerate()
            .map(|(n, &at)| (at, n as u64))
            .collect();
        let mut docs = Vec::with_capacity(out.docs.len());
        for (at, doc) in &out.docs {
            // A document of a shard always comes from a file of its group. Anything else is a
            // bug, and the run saves nothing.
            docs.push((
                *place.get(at)?,
                SavedDoc {
                    path: doc.path.clone(),
                    facts: doc.facts.clone(),
                },
            ));
        }
        // Name every field, so that a new field of the report fails to compile here. The
        // shard report holds only the fields below. The others belong to the whole run.
        let IndexReport {
            graph_cache_enabled: _,
            graph_cache_hits: _,
            graph_cache_misses: _,
            graph_cache_failures: _,
            root_reuse_enabled: _,
            root_reuse: _,
            files_discovered: _,
            files_indexed: _,
            files_skipped,
            files_shadowed,
            discovery_skipped: _,
            declarations: _,
            occurrences: _,
            references_resolved: _,
            references_external: _,
            references_unresolved: _,
            references_ambiguous: _,
            references_union: _,
            references_bounded: _,
            bounded_by_kind: _,
            search_work,
            unresolved_reasons: _,
            unjoined_end_kinds: _,
            multi_target: _,
            diagnostics,
            lost_files,
            losses,
            stale_files: _,
            memo_runs: _,
        } = &out.report;
        Some(Self {
            docs,
            bindings: out.bindings.clone(),
            files_skipped: *files_skipped as u64,
            files_shadowed: *files_shadowed as u64,
            lost_files: lost_files
                .iter()
                .map(|l| SavedLost {
                    path: l.path.clone(),
                    pack: l.pack.clone(),
                    real_path: l.real_path.clone(),
                    reason: l.reason.code().to_owned(),
                    sha256: l.sha256.clone(),
                })
                .collect(),
            losses: losses
                .iter()
                .map(|l| SavedLoss {
                    path: match &l.scope {
                        LossScope::Path(path) => Some(path.clone()),
                        LossScope::Run => None,
                    },
                    reason: l.reason.code().to_owned(),
                })
                .collect(),
            diagnostics: diagnostics
                .iter()
                .map(|d| SavedDiagnostic {
                    severity: d.severity,
                    stage: d.stage,
                    file: d.file.clone(),
                    range: d.range,
                    code: d.code.to_owned(),
                    message: d.message.clone(),
                })
                .collect(),
            search_work: *search_work,
        })
    }
}

/// Build the output of a shard from its saved form. `None` when the saved form does not fit the
/// files of the group. A fingerprint match makes that impossible, so the check is a guard.
fn restore(cx: &ShardContext, group: &[usize], saved: Saved) -> Option<ShardOutput> {
    let mut docs = Vec::with_capacity(saved.docs.len());
    for (place, doc) in saved.docs {
        let at = *group.get(usize::try_from(place).ok()?)?;
        let file = cx.files[at];
        if file.path != doc.path {
            return None;
        }
        let stored = cx.store.get(file).as_ref().ok()?;
        docs.push((
            at,
            Doc {
                path: doc.path,
                source: Arc::clone(&stored.text),
                facts: doc.facts,
                declared: Vec::new(),
            },
        ));
    }
    let report = IndexReport {
        files_skipped: usize::try_from(saved.files_skipped).ok()?,
        files_shadowed: usize::try_from(saved.files_shadowed).ok()?,
        // A reason that this build does not know makes the saved form unusable: a miss.
        lost_files: saved
            .lost_files
            .into_iter()
            .map(|l| {
                Some(LostFile {
                    path: l.path,
                    pack: l.pack,
                    real_path: l.real_path,
                    reason: LossReason::from_code(&l.reason)?,
                    sha256: l.sha256,
                })
            })
            .collect::<Option<_>>()?,
        losses: saved
            .losses
            .into_iter()
            .map(|l| {
                let reason = LossReason::from_code(&l.reason)?;
                Some(match l.path {
                    Some(path) => InputLoss::at(path, reason),
                    None => InputLoss::run(reason),
                })
            })
            .collect::<Option<_>>()?,
        diagnostics: saved
            .diagnostics
            .into_iter()
            .map(|d| Diagnostic {
                severity: d.severity,
                stage: d.stage,
                file: d.file,
                range: d.range,
                code: intern(&d.code),
                message: d.message,
            })
            .collect(),
        search_work: saved.search_work,
        ..IndexReport::default()
    };
    Some(ShardOutput {
        docs,
        bindings: saved.bindings,
        report,
    })
}
