//! A memo of the stitcher searches, for a [`Session`](crate::Session).
//!
//! One run records, for each reference, every probe that its search made: each candidate lookup
//! and each degree read. A probe has a signature of what it found. A later run asks the same
//! probes of the new database. A reference whose probes give the same signatures keeps its
//! result. Other references search again.
//!
//! A [`Session`](crate::Session) keeps the memo in memory. A run with a graph cache keeps it in
//! the cache file, one row for each root, pack, and shard (see `store`). A later process loads
//! the row, and it reuses what the edits left valid.
//!
//! # Probes
//!
//! Many references make the same probe. The memo holds each probe once for each shard, in a
//! table, with one signature. A reference holds the numbers of its probes.
//!
//! # Node keys
//!
//! A signature names every node by a key. The rules of the fork give a node a local id in the
//! order of the walk, so an edit shifts every later id of its file. The memo keeps a table of keys
//! for each file. After an edit, it aligns the old and the new node lists of the file by the
//! description of each node (kind, symbol, flags, syntax type), from the start and from the end.
//! A node outside the changed window keeps its key.
//!
//! # Fallback
//!
//! A fingerprint covers every input that changes the result of all references: the limits, the
//! rules, the grammars, the dialects, the external assets, the support files, and the pack. When
//! the fingerprint of a shard changes, the memo drops the whole shard and searches every
//! reference again.
//!
//! # Persistence
//!
//! A stored row decodes to the same state as the memory of a session. The row names the root,
//! the pack, and the shard that it belongs to, and it carries a generation number. A row that
//! fails any check is a cold start for its shard, and the run replaces it. The checks are the
//! checksum of the cache, the format, the name of the shard, and the sizes of the tables. A
//! write replaces the row in one transaction, and only when no other run wrote a later
//! generation. The cache keeps rows for the running executable only, because the node
//! descriptions hash with the standard hasher, which no release promises to keep.

mod store;

use super::*;
use controlled_option::ControlledOption;
use stack_graphs::CancellationError;
use stack_graphs::graph::{Degree, File, NodeID};
use stack_graphs::partial::{
    PartialScopeStack, PartialScopedSymbol, PartialSymbolStack, SymbolStackVariable,
};
use stack_graphs::stitching::ForwardCandidates;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Mutex;

type NodeKey = u64;
type Sig = [u8; 16];

const ROOT_KEY: NodeKey = 1;
const JUMP_KEY: NodeKey = 2;
const SEQ_BITS: u32 = 40;
const SEQ_MASK: u64 = (1 << SEQ_BITS) - 1;
/// The signature of a probe that the new database cannot answer, such as a node that is gone.
const MISSING: Sig = [0xFF; 16];

/// What the memo did for one shard in one call of `index`.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ShardRun {
    /// The id of the language pack.
    pub pack: String,
    /// The shard name. A project without shards has the name `.`.
    pub shard: String,
    /// The memo held nothing for this shard, so every reference searched.
    pub cold: bool,
    /// Why the memo dropped the whole shard, when it did.
    pub fallback: Option<String>,
    /// The number of references of the shard.
    pub refs_total: usize,
    /// References that kept their earlier result.
    pub reused: usize,
    /// References that searched again because their file changed.
    pub stale_file_changed: usize,
    /// References that searched because the memo held no entry for them.
    pub stale_new: usize,
    /// References that searched again because a probe gave another signature.
    pub stale_dependency: usize,
    /// References that searched again because the memo could not rebuild the earlier result.
    pub stale_reconstruct: usize,
    /// The work of the searches of all references, as a clean run counts it.
    pub work_total: usize,
    /// The work of the searches that this run made.
    pub work_rerun: usize,
    /// The probes that the run asked of the new database to decide on reuse.
    pub probes_replayed: usize,
    /// Audit mode: reused results that differ from a new search. It must be zero.
    pub audit_unsound: usize,
    /// Audit mode: references that searched again with the same result as before.
    pub audit_unneeded: usize,
    /// Audit mode: references that searched again with another result.
    pub audit_needed: usize,
    /// Audit mode: a few reused results that differ from a new search.
    pub audit_samples: Vec<String>,
    /// The generation of the stored memo that the run loaded. Zero when it loaded none, or when
    /// the memo is not stored.
    pub loaded_generation: u64,
    /// The run wrote the memo of this shard to the cache file.
    pub saved: bool,
}

/// The kind of a probe. Two probes with equal parts are one probe.
#[derive(Clone, Debug, PartialEq, Eq, Hash, bincode::Encode, bincode::Decode)]
enum Probe {
    /// The lookup of the paths that start at the root node with these symbols.
    Root { symbols: Vec<String>, var: bool },
    /// The lookup of the paths that start at a node.
    Node(NodeKey),
    /// The read of the number of incoming paths of a node.
    Degree(NodeKey),
}

/// The probes of a shard, each with the signature that it gave.
#[derive(Default)]
struct ProbeTable {
    probes: Vec<Probe>,
    sigs: Vec<Sig>,
}

impl ProbeTable {
    fn bytes(&self) -> usize {
        let heap: usize = self
            .probes
            .iter()
            .map(|p| match p {
                Probe::Root { symbols, .. } => symbols.iter().map(|s| s.capacity() + 24).sum(),
                _ => 0,
            })
            .sum();
        self.probes.capacity() * size_of::<Probe>() + self.sigs.capacity() * size_of::<Sig>() + heap
    }
}

/// A probe table that threads fill during a run.
#[derive(Default)]
struct Interner {
    table: ProbeTable,
    ids: HashMap<Probe, u32>,
}

impl Interner {
    fn intern(&mut self, probe: Probe, sig: Sig) -> u32 {
        if let Some(&id) = self.ids.get(&probe) {
            debug_assert_eq!(
                self.table.sigs[id as usize], sig,
                "a probe gave two answers"
            );
            return id;
        }
        let id = self.table.probes.len() as u32;
        self.table.probes.push(probe.clone());
        self.table.sigs.push(sig);
        self.ids.insert(probe, id);
        id
    }
}

/// The ends of a path: the node where the path ends, and the definitions on the way.
#[derive(Clone, Debug, bincode::Encode, bincode::Decode)]
struct EndIds {
    end: NodeKey,
    definitions: Box<[NodeKey]>,
}

/// The result of one search, and the probes that the search made.
#[derive(Debug, bincode::Encode, bincode::Decode)]
struct RefMemo {
    /// The numbers of the probes in the table of the shard, sorted.
    probes: Box<[u32]>,
    kept: Box<[EndIds]>,
    all: Box<[EndIds]>,
    bound: Option<Bound>,
    counters: Option<(usize, usize, usize)>,
    /// The search panicked or failed. Never reuse it.
    unreusable: bool,
}

/// The keys of the nodes of one file.
struct FileStable {
    /// The local ids of the nodes, sorted.
    ids: Vec<u32>,
    /// A description of each node, in the order of `ids`.
    desc: Vec<u64>,
    /// The key of each node, in the order of `ids`.
    stable: Vec<NodeKey>,
    /// The keys with their local ids, sorted by key.
    by_key: Vec<(NodeKey, u32)>,
}

#[derive(Clone, Default)]
struct FileNumbers {
    by_name: HashMap<String, u32>,
    /// The name of each file number. Number 0 is unused.
    names: Vec<String>,
}

impl FileNumbers {
    fn number(&mut self, name: &str) -> u32 {
        if let Some(n) = self.by_name.get(name) {
            return *n;
        }
        if self.names.is_empty() {
            self.names.push(String::new());
        }
        let n = self.names.len() as u32;
        self.names.push(name.to_string());
        self.by_name.insert(name.to_string(), n);
        n
    }
}

/// The results of the searches of a run, and the path signatures that the searches computed.
type Traced = (Vec<(RawBinding, RefMemo)>, Vec<(u32, u32, Sig)>);

/// The identity of a reference: the number of its file and the local id of its node.
type RefKey = (u32, u32);

/// What the memo keeps for one shard.
struct ShardMemo {
    fingerprint: Sig,
    file_keys: HashMap<String, Sig>,
    refs: HashMap<RefKey, RefMemo>,
    probes: ProbeTable,
    stables: HashMap<String, Arc<FileStable>>,
    numbers: FileNumbers,
    next_seq: u64,
    /// The signature of each path of each file, by file name and ordinal.
    path_sigs: HashMap<String, Vec<Option<Sig>>>,
    /// The run that stored this state.
    epoch: u64,
}

/// A shard of one pack in one project root.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ShardKey {
    root: PathBuf,
    pack: String,
    shard: Option<String>,
}

#[derive(Default)]
struct MemoInner {
    shards: HashMap<ShardKey, ShardMemo>,
    runs: Vec<ShardRun>,
    /// The number of the current run. `begin_run` raises it.
    epoch: u64,
}

/// The memo of a session. A clone shares the state. The type is opaque: [`Session`](crate::Session) makes and keeps it, and [`analyze`](crate::analyze) takes it.
#[derive(Clone, Default)]
pub struct ResolveMemo {
    inner: Arc<Mutex<MemoInner>>,
    /// Search every reference again and compare it with the decision of the memo.
    audit: bool,
    /// Keep the state of each shard in the graph cache file, not in memory.
    persist: bool,
}

impl std::fmt::Debug for ResolveMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ResolveMemo")
    }
}

impl ResolveMemo {
    pub(crate) fn new(audit: bool) -> Self {
        Self {
            inner: Arc::default(),
            audit,
            persist: false,
        }
    }

    /// A memo that lives in the graph cache file. The state of a shard is not kept in memory
    /// between the shards of the run. A shard without a cache gets a plain search.
    pub(crate) fn persistent() -> Self {
        Self {
            persist: true,
            ..Self::default()
        }
    }

    /// The memo of a run with a graph cache, or `None` when the run has no cache or the user
    /// turned the memo off with `SCIPPY_RESOLVE_MEMO=off`.
    pub(crate) fn persistent_for(request: &crate::IndexRequest) -> Option<Self> {
        request.graph_cache.as_ref()?;
        let off = std::env::var("SCIPPY_RESOLVE_MEMO")
            .is_ok_and(|v| v.eq_ignore_ascii_case("off") || v == "0");
        (!off).then(Self::persistent)
    }

    /// Whether the memo keeps its state in the graph cache file.
    pub(crate) fn is_persistent(&self) -> bool {
        self.persist
    }

    /// Start a run. The memo of a shard that no later run of the session touches is dropped by
    /// [`ResolveMemo::end_run`].
    pub(crate) fn begin_run(&self) {
        self.inner.lock().unwrap().epoch += 1;
    }

    /// Drop the state of every shard that the run did not touch, such as a deleted shard.
    pub(crate) fn end_run(&self) {
        let mut inner = self.inner.lock().unwrap();
        let epoch = inner.epoch;
        inner.shards.retain(|_, shard| shard.epoch == epoch);
    }

    pub(crate) fn take_runs(&self) -> Vec<ShardRun> {
        std::mem::take(&mut self.inner.lock().unwrap().runs)
    }

    /// The size of the state in bytes, computed from the sizes of its tables.
    pub(crate) fn retained_bytes(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.shards.values().map(ShardMemo::bytes).sum()
    }

    pub(crate) fn forget(&self) {
        self.inner.lock().unwrap().shards.clear();
    }
}

impl ShardMemo {
    fn bytes(&self) -> usize {
        let ends = |list: &[EndIds]| -> usize {
            size_of_val(list) + list.iter().map(|e| e.definitions.len() * 8).sum::<usize>()
        };
        let mut total = self.refs.capacity() * (size_of::<(RefKey, RefMemo)>() + 1);
        for entry in self.refs.values() {
            total += entry.probes.len() * 4 + ends(&entry.kept) + ends(&entry.all);
        }
        total += self.probes.bytes();
        for (name, sigs) in &self.path_sigs {
            total += name.capacity() + 24 + sigs.capacity() * size_of::<Option<Sig>>();
        }
        for (name, t) in &self.stables {
            total += name.capacity()
                + 24
                + t.ids.capacity() * 4
                + t.desc.capacity() * 8
                + t.stable.capacity() * 8
                + t.by_key.capacity() * size_of::<(NodeKey, u32)>();
        }
        total + self.file_keys.len() * (size_of::<Sig>() + 48)
    }
}

// ---- node keys ----

fn byte_span_free_desc(graph: &StackGraph, node: Handle<Node>) -> u64 {
    let mut h = DefaultHasher::new();
    let n = &graph[node];
    std::mem::discriminant(n).hash(&mut h);
    n.symbol().map(|s| &graph[s]).hash(&mut h);
    (
        n.is_definition(),
        n.is_reference(),
        n.is_exported_scope(),
        n.is_endpoint(),
    )
        .hash(&mut h);
    graph.syntax_type(node).map(|s| &graph[s]).hash(&mut h);
    h.finish()
}

/// For each partial path of the database: its file and its place in the paths of the file.
/// The paths of a file are file-local, so the signature of a path of an unchanged file is the
/// same in every run.
struct PathIndex {
    /// Indexed by the handle of the path. The file is a file handle index, 0 for none.
    file_idx: Vec<u32>,
    ordinal: Vec<u32>,
    /// The number of paths of each file, indexed by file handle index.
    counts: Vec<u32>,
}

impl PathIndex {
    fn build(graph: &StackGraph, database: &Database) -> Self {
        let n = database.iter_partial_paths().count() + 2;
        let mut index = PathIndex {
            file_idx: vec![0; n],
            ordinal: vec![0; n],
            counts: vec![0; graph.iter_files().count() + 2],
        };
        for h in database.iter_partial_paths() {
            let p = &database[h];
            let file = graph[p.end_node]
                .file()
                .or_else(|| graph[p.start_node].file());
            let idx = file.map_or(0, |f| f.as_usize());
            index.file_idx[h.as_usize()] = idx as u32;
            index.ordinal[h.as_usize()] = index.counts[idx];
            index.counts[idx] += 1;
        }
        index
    }
}

/// The tables of one run. The threads of the run share them.
struct Tables {
    index: PathIndex,
    /// The signatures that earlier runs computed, indexed by file handle index and ordinal.
    persist: Vec<Vec<Option<Sig>>>,
    old: HashMap<String, Arc<FileStable>>,
    /// The files whose input key changed, or that are new.
    changed: HashSet<String>,
    built: Mutex<HashMap<String, Arc<FileStable>>>,
    numbers: Mutex<FileNumbers>,
    next_seq: std::sync::atomic::AtomicU64,
    /// The probes of the run.
    interner: Mutex<Interner>,
}

impl Tables {
    fn file(&self, graph: &StackGraph, file: Handle<File>) -> Arc<FileStable> {
        let name = graph[file].name().to_string();
        let mut built = self.built.lock().unwrap();
        if let Some(found) = built.get(&name) {
            return Arc::clone(found);
        }
        let old = self.old.get(&name);
        let table = match old {
            Some(old) if !self.changed.contains(&name) => Arc::clone(old),
            _ => Arc::new(self.compute(graph, file, &name, old.map(Arc::as_ref))),
        };
        built.insert(name, Arc::clone(&table));
        table
    }

    fn compute(
        &self,
        graph: &StackGraph,
        file: Handle<File>,
        name: &str,
        old: Option<&FileStable>,
    ) -> FileStable {
        let mut nodes: Vec<(u32, u64)> = graph
            .nodes_for_file(file)
            .map(|n| (graph[n].id().local_id(), byte_span_free_desc(graph, n)))
            .collect();
        nodes.sort_unstable();
        let ids: Vec<u32> = nodes.iter().map(|n| n.0).collect();
        let desc: Vec<u64> = nodes.iter().map(|n| n.1).collect();
        let number = u64::from(self.numbers.lock().unwrap().number(name));
        let fresh_key = || {
            let seq = self
                .next_seq
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (number << SEQ_BITS) | (seq & SEQ_MASK)
        };
        let stable: Vec<NodeKey> = match old {
            None => ids.iter().map(|_| fresh_key()).collect(),
            Some(old) => {
                // Keep the keys of the common start and the common end of the two lists.
                let (n_old, n_new) = (old.desc.len(), desc.len());
                let common = n_old.min(n_new);
                let mut p = 0;
                while p < common && old.desc[p] == desc[p] {
                    p += 1;
                }
                let mut q = 0;
                while q < common - p && old.desc[n_old - 1 - q] == desc[n_new - 1 - q] {
                    q += 1;
                }
                let mut out = vec![0u64; n_new];
                out[..p].copy_from_slice(&old.stable[..p]);
                for k in 0..q {
                    out[n_new - 1 - k] = old.stable[n_old - 1 - k];
                }
                for slot in out.iter_mut().take(n_new - q).skip(p) {
                    *slot = fresh_key();
                }
                out
            }
        };
        let mut by_key: Vec<(NodeKey, u32)> =
            stable.iter().copied().zip(ids.iter().copied()).collect();
        by_key.sort_unstable();
        FileStable {
            ids,
            desc,
            stable,
            by_key,
        }
    }
}

/// A thread's view of the tables, with a cache of the file tables.
struct StableView<'a> {
    st: &'a Tables,
    files: HashMap<Handle<File>, Arc<FileStable>>,
    /// The file of each file number, `None` when the graph lacks it.
    by_number: HashMap<u32, Option<Handle<File>>>,
}

impl<'a> StableView<'a> {
    fn new(st: &'a Tables) -> Self {
        Self {
            st,
            files: HashMap::new(),
            by_number: HashMap::new(),
        }
    }

    fn table(&mut self, graph: &StackGraph, file: Handle<File>) -> Arc<FileStable> {
        if let Some(t) = self.files.get(&file) {
            return Arc::clone(t);
        }
        let t = self.st.file(graph, file);
        self.files.insert(file, Arc::clone(&t));
        t
    }

    fn node_key(&mut self, graph: &StackGraph, node: Handle<Node>) -> NodeKey {
        let id = graph[node].id();
        match id.file() {
            None if id.is_root() => ROOT_KEY,
            None => JUMP_KEY,
            Some(file) => {
                let table = self.table(graph, file);
                match table.ids.binary_search(&id.local_id()) {
                    Ok(at) => table.stable[at],
                    // A node that the table lacks: never equal to a recorded key.
                    Err(_) => u64::MAX - u64::from(id.local_id()),
                }
            }
        }
    }

    fn id_key(&mut self, graph: &StackGraph, id: NodeID) -> NodeKey {
        match graph.node_for_id(id) {
            Some(node) => self.node_key(graph, node),
            None => u64::MAX,
        }
    }

    fn key_node(&mut self, graph: &StackGraph, key: NodeKey) -> Option<Handle<Node>> {
        if key == ROOT_KEY {
            return Some(StackGraph::root_node());
        }
        if key == JUMP_KEY {
            return Some(StackGraph::jump_to_node());
        }
        let number = (key >> SEQ_BITS) as u32;
        let file = match self.by_number.get(&number) {
            Some(file) => *file,
            None => {
                let name = {
                    let numbers = self.st.numbers.lock().unwrap();
                    numbers.names.get(number as usize).cloned()
                };
                let file = name.and_then(|name| graph.get_file(&name));
                self.by_number.insert(number, file);
                file
            }
        }?;
        let table = self.table(graph, file);
        let at = table.by_key.binary_search_by_key(&key, |e| e.0).ok()?;
        graph.node_for_id(NodeID::new_in_file(file, table.by_key[at].1))
    }
}

// ---- signatures ----

/// A digest of the attributes of a node that the stitcher or `end_of` can read.
fn node_digest(graph: &StackGraph, view: &mut StableView, node: Handle<Node>) -> u64 {
    let mut h = DefaultHasher::new();
    view.node_key(graph, node).hash(&mut h);
    byte_span_free_desc(graph, node).hash(&mut h);
    let scope = graph[node].scope().map(|id| view.id_key(graph, id));
    scope.hash(&mut h);
    h.finish()
}

struct SigCaches<'a> {
    paths: HashMap<Handle<PartialPath>, Sig>,
    /// The number and the signature of each probe that this thread made.
    probe_ids: HashMap<Probe, (u32, Sig)>,
    hashed: usize,
    /// Signatures that this cache computed: file index, ordinal, signature.
    new_sigs: Vec<(u32, u32, Sig)>,
    view: StableView<'a>,
}

impl<'a> SigCaches<'a> {
    fn new(st: &'a Tables) -> Self {
        Self {
            paths: HashMap::new(),
            probe_ids: HashMap::new(),
            hashed: 0,
            new_sigs: Vec::new(),
            view: StableView::new(st),
        }
    }

    /// The number of a probe in the table of the run. Add the probe when the table lacks it.
    fn intern(&mut self, probe: Probe, sig: Sig) -> u32 {
        if let Some((id, _)) = self.probe_ids.get(&probe) {
            return *id;
        }
        let id = self
            .view
            .st
            .interner
            .lock()
            .unwrap()
            .intern(probe.clone(), sig);
        self.probe_ids.insert(probe, (id, sig));
        id
    }
}

fn render_scope_stack(
    graph: &StackGraph,
    partials: &mut PartialPaths,
    view: &mut StableView,
    stack: PartialScopeStack,
    out: &mut String,
    nodes: &mut Vec<Handle<Node>>,
) {
    let scopes: Vec<Handle<Node>> = stack.iter_scopes(partials).collect();
    out.push('(');
    for node in scopes {
        let _ = write!(out, "{},", view.node_key(graph, node));
        nodes.push(node);
    }
    if let Some(v) = stack.variable() {
        let _ = write!(out, "var{v:?}");
    }
    out.push(')');
}

fn render_symbol_stack(
    graph: &StackGraph,
    partials: &mut PartialPaths,
    view: &mut StableView,
    stack: PartialSymbolStack,
    out: &mut String,
    nodes: &mut Vec<Handle<Node>>,
) {
    let items: Vec<PartialScopedSymbol> = stack.iter(partials).collect();
    out.push('[');
    for item in items {
        let _ = write!(out, "{}", &graph[item.symbol]);
        if let Some(scopes) = item.scopes.into_option() {
            out.push('/');
            render_scope_stack(graph, partials, view, scopes, out, nodes);
        }
        out.push(',');
    }
    if let Some(v) = stack.variable() {
        let _ = write!(out, "var{v:?}");
    }
    out.push(']');
}

/// The text of a path with node keys, and the nodes that it names.
fn render_path(
    graph: &StackGraph,
    partials: &mut PartialPaths,
    view: &mut StableView,
    path: &PartialPath,
) -> (String, Vec<Handle<Node>>) {
    let mut out = String::new();
    let mut nodes = vec![path.start_node, path.end_node];
    let _ = write!(
        out,
        "{}>{}",
        view.node_key(graph, path.start_node),
        view.node_key(graph, path.end_node)
    );
    render_symbol_stack(
        graph,
        partials,
        view,
        path.symbol_stack_precondition,
        &mut out,
        &mut nodes,
    );
    render_symbol_stack(
        graph,
        partials,
        view,
        path.symbol_stack_postcondition,
        &mut out,
        &mut nodes,
    );
    render_scope_stack(
        graph,
        partials,
        view,
        path.scope_stack_precondition,
        &mut out,
        &mut nodes,
    );
    render_scope_stack(
        graph,
        partials,
        view,
        path.scope_stack_postcondition,
        &mut out,
        &mut nodes,
    );
    let edges: Vec<_> = path.edges.iter(partials).collect();
    out.push('{');
    for edge in edges {
        let key = view.id_key(graph, edge.source_node_id);
        let _ = write!(out, "{}:{},", key, edge.precedence);
        nodes.extend(graph.node_for_id(edge.source_node_id));
    }
    out.push('}');
    (out, nodes)
}

fn path_sig(
    graph: &StackGraph,
    partials: &mut PartialPaths,
    view: &mut StableView,
    path: &PartialPath,
) -> Sig {
    let (text, nodes) = render_path(graph, partials, view, path);
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let mut digests: Vec<u64> = nodes
        .into_iter()
        .map(|n| node_digest(graph, view, n))
        .collect();
    digests.sort_unstable();
    digests.dedup();
    for d in digests {
        hasher.update(d.to_le_bytes());
    }
    let full = hasher.finalize();
    let mut sig = [0u8; 16];
    sig.copy_from_slice(&full[..16]);
    sig
}

fn list_sig(
    graph: &StackGraph,
    partials: &mut PartialPaths,
    database: &Database,
    found: &[Handle<PartialPath>],
    caches: &mut SigCaches,
) -> Sig {
    let mut hasher = Sha256::new();
    hasher.update((found.len() as u64).to_le_bytes());
    for handle in found {
        let sig = match caches.paths.get(handle) {
            Some(sig) => *sig,
            None => {
                let st = caches.view.st;
                let (file, ordinal) = (
                    st.index.file_idx[handle.as_usize()],
                    st.index.ordinal[handle.as_usize()],
                );
                let known = st
                    .persist
                    .get(file as usize)
                    .and_then(|v| v.get(ordinal as usize))
                    .copied()
                    .flatten();
                let sig = match known {
                    Some(sig) => sig,
                    None => {
                        caches.hashed += 1;
                        let sig = path_sig(graph, partials, &mut caches.view, &database[*handle]);
                        caches.new_sigs.push((file, ordinal, sig));
                        sig
                    }
                };
                caches.paths.insert(*handle, sig);
                sig
            }
        };
        hasher.update(sig);
    }
    let full = hasher.finalize();
    let mut sig = [0u8; 16];
    sig.copy_from_slice(&full[..16]);
    sig
}

fn degree_code(degree: Degree) -> u8 {
    match degree {
        Degree::Zero => 0,
        Degree::One => 1,
        Degree::Multiple => 2,
    }
}

/// The signature of a degree read.
fn degree_sig(degree: Degree) -> Sig {
    let mut sig = [0u8; 16];
    sig[0] = degree_code(degree);
    sig
}

// ---- the traced search ----

struct TraceCandidates<'a, 'b> {
    graph: &'a StackGraph,
    partials: &'a mut PartialPaths,
    database: &'a Database,
    caches: &'a mut SigCaches<'b>,
    /// The numbers of the lookups of this search.
    lookups: BTreeSet<u32>,
    degrees: RefCell<HashMap<Handle<Node>, Degree>>,
    found: Vec<Handle<PartialPath>>,
}

impl ForwardCandidates<Handle<PartialPath>, PartialPath, Database, CancellationError>
    for TraceCandidates<'_, '_>
{
    fn get_forward_candidates<R>(&mut self, path: &PartialPath, result: &mut R)
    where
        R: Extend<Handle<PartialPath>>,
    {
        let probe = if self.graph[path.end_node].is_root() {
            let symbols = path
                .symbol_stack_postcondition
                .iter(self.partials)
                .map(|s| self.graph[s.symbol].to_string())
                .collect();
            Probe::Root {
                symbols,
                var: path.symbol_stack_postcondition.has_variable(),
            }
        } else {
            Probe::Node(self.caches.view.node_key(self.graph, path.end_node))
        };
        self.found.clear();
        self.database.find_candidate_partial_paths(
            self.graph,
            self.partials,
            path,
            &mut self.found,
        );
        let known = self.caches.probe_ids.get(&probe).map(|(id, _)| *id);
        let id = match known {
            Some(id) => id,
            None => {
                let sig = list_sig(
                    self.graph,
                    self.partials,
                    self.database,
                    &self.found,
                    self.caches,
                );
                self.caches.intern(probe, sig)
            }
        };
        self.lookups.insert(id);
        result.extend(self.found.iter().copied());
    }

    fn get_joining_candidate_degree(&self, path: &PartialPath) -> Degree {
        let degree = self.database.get_incoming_path_degree(path.end_node);
        self.degrees.borrow_mut().insert(path.end_node, degree);
        degree
    }

    fn get_graph_partials_and_db(&mut self) -> (&StackGraph, &mut PartialPaths, &Database) {
        (self.graph, self.partials, self.database)
    }
}

/// The nodes of the end of a path, as handles.
#[derive(Clone)]
struct EndHandles {
    end: Handle<Node>,
    definitions: Vec<Handle<Node>>,
}

fn end_handles_of(graph: &StackGraph, partials: &PartialPaths, path: &PartialPath) -> EndHandles {
    let definitions = path
        .edges
        .iter_unordered(partials)
        .filter_map(|edge| graph.node_for_id(edge.source_node_id))
        .filter(|&node| graph[node].is_definition())
        .collect();
    EndHandles {
        end: path.end_node,
        definitions,
    }
}

fn end_ids(graph: &StackGraph, view: &mut StableView, h: &EndHandles) -> EndIds {
    let mut definitions: Vec<NodeKey> = h
        .definitions
        .iter()
        .map(|&n| view.node_key(graph, n))
        .collect();
    definitions.sort_unstable();
    definitions.dedup();
    EndIds {
        end: view.node_key(graph, h.end),
        definitions: definitions.into_boxed_slice(),
    }
}

/// Build the end from node keys. It repeats `end_of`, with the nodes of the current graph.
fn raw_end_from_ids(
    graph: &StackGraph,
    view: &mut StableView,
    ids: &EndIds,
    external: &HashSet<String>,
    reference_name: Option<Handle<Symbol>>,
) -> Option<RawEnd> {
    let end = view.key_node(graph, ids.end)?;
    let place = place_of(graph, end, external);
    let mut definitions = Vec::new();
    for key in ids.definitions.iter() {
        definitions.push(view.key_node(graph, *key)?);
    }
    let places = |keep: &dyn Fn(Handle<Node>) -> bool| {
        let mut found: Vec<Place> = definitions
            .iter()
            .filter(|&&node| keep(node))
            .filter_map(|&node| place_of(graph, node, external))
            .filter(|p| Some(p) != place.as_ref())
            .collect();
        found.sort();
        found.dedup();
        found
    };
    let through = places(&|_| true);
    let echo = places(&|node| reference_name.is_some() && graph[node].symbol() == reference_name);
    Some(RawEnd {
        place,
        syntax_type: graph
            .source_info(end)
            .and_then(|info| info.syntax_type.into_option())
            .map(|h| graph[h].to_string()),
        through,
        echo,
    })
}

/// The search of `resolve_one`, with the probes recorded.
#[allow(clippy::too_many_arguments)]
fn resolve_traced(
    graph: &StackGraph,
    partials: &mut PartialPaths,
    database: &Database,
    external: &HashSet<String>,
    config: StitcherConfig,
    node: Handle<Node>,
    reference: SourceAnchor,
    caches: &mut SigCaches,
) -> (RawBinding, RefMemo) {
    let reference_name = graph[node].symbol();
    let mut kept: Vec<(PartialPath, RawEnd, EndHandles)> = Vec::new();
    let mut all: BTreeSet<RawEnd> = BTreeSet::new();
    let mut all_handles: Vec<EndHandles> = Vec::new();
    let searched = catch_unwind(AssertUnwindSafe(|| {
        partials.with_scope(|partials| {
            let mut candidates = TraceCandidates {
                graph,
                partials,
                database,
                caches: &mut *caches,
                lookups: BTreeSet::new(),
                degrees: RefCell::new(HashMap::new()),
                found: Vec::new(),
            };
            let stats = ForwardPartialPathStitcher::find_all_complete_partial_paths(
                &mut candidates,
                std::iter::once(node),
                config,
                &stack_graphs::NoCancellation,
                |graph, partials, path: &PartialPath| {
                    let end = end_of(graph, partials, path, external, reference_name);
                    let handles = end_handles_of(graph, partials, path);
                    all.insert(end.clone());
                    all_handles.push(handles.clone());
                    if kept
                        .iter()
                        .any(|(other, _, _)| other.shadows(partials, path))
                    {
                        return;
                    }
                    kept.retain(|(other, _, _)| !path.shadows(partials, other));
                    kept.push((path.clone(), end, handles));
                },
            );
            (stats, candidates.lookups, candidates.degrees.into_inner())
        })
    }));
    let mut counters = None;
    let mut unreusable = false;
    let mut probes: BTreeSet<u32> = BTreeSet::new();
    let bound = match searched {
        Ok((Ok(stats), lookups, degrees)) => {
            probes = lookups;
            for (n, degree) in degrees {
                let key = caches.view.node_key(graph, n);
                probes.insert(caches.intern(Probe::Degree(key), degree_sig(degree)));
            }
            counters = Some((stats.work, stats.peak_queue_len, stats.arena_cells_added));
            stats.bounded.map(|b| match b {
                StitchBound::Work => Bound::Work,
                StitchBound::QueueLength => Bound::QueueLength,
                StitchBound::ArenaCells => Bound::ArenaCells,
                StitchBound::PathLength => Bound::Failed,
            })
        }
        Ok((Err(_), _, _)) | Err(_) => {
            unreusable = true;
            Some(Bound::Failed)
        }
    };
    let kept_ids: Box<[EndIds]> = kept
        .iter()
        .map(|(_, _, h)| end_ids(graph, &mut caches.view, h))
        .collect();
    let all_ids: Box<[EndIds]> = all_handles
        .iter()
        .map(|h| end_ids(graph, &mut caches.view, h))
        .collect();
    let ends: BTreeSet<RawEnd> = kept.into_iter().map(|(_, end, _)| end).collect();
    let shadowed_ends = all.difference(&ends).cloned().collect();
    (
        RawBinding {
            reference,
            ends: ends.into_iter().collect(),
            shadowed_ends,
            bound,
        },
        RefMemo {
            probes: probes.into_iter().collect(),
            kept: kept_ids,
            all: all_ids,
            bound,
            counters,
            unreusable,
        },
    )
}

/// Rebuild the binding of a memo entry from the current graph.
fn reconstruct(
    graph: &StackGraph,
    view: &mut StableView,
    external: &HashSet<String>,
    node: Handle<Node>,
    reference: &SourceAnchor,
    memo: &RefMemo,
) -> Option<RawBinding> {
    let reference_name = graph[node].symbol();
    let mut ends = BTreeSet::new();
    for ids in memo.kept.iter() {
        ends.insert(raw_end_from_ids(
            graph,
            view,
            ids,
            external,
            reference_name,
        )?);
    }
    let mut all = BTreeSet::new();
    for ids in memo.all.iter() {
        all.insert(raw_end_from_ids(
            graph,
            view,
            ids,
            external,
            reference_name,
        )?);
    }
    let shadowed_ends = all.difference(&ends).cloned().collect();
    Some(RawBinding {
        reference: reference.clone(),
        ends: ends.into_iter().collect(),
        shadowed_ends,
        bound: memo.bound,
    })
}

// ---- the engine side ----

fn sha16(parts: &[&[u8]]) -> Sig {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    let full = hasher.finalize();
    let mut sig = [0u8; 16];
    sig.copy_from_slice(&full[..16]);
    sig
}

/// The key of the inputs of one file graph: dialect, path, text, and globals.
fn file_key(dialect: usize, path: &str, source: &str, globals: &[(String, String)]) -> Sig {
    let globals = format!("{globals:?}");
    sha16(&[
        &dialect.to_le_bytes(),
        path.as_bytes(),
        source.as_bytes(),
        globals.as_bytes(),
    ])
}

/// The inputs of one engine that the memo must see: the files, the support files, and the rules.
pub(super) struct Inputs {
    /// The input key of each file, by path.
    files: HashMap<String, Sig>,
    /// A digest of the rules and the external assets.
    assets: Sig,
    /// The text of the support files and the file list that they read.
    support: Vec<u8>,
}

impl Inputs {
    pub(super) fn new(assets_key: &str) -> Self {
        Self {
            files: HashMap::new(),
            assets: sha16(&[assets_key.as_bytes()]),
            support: Vec::new(),
        }
    }

    pub(super) fn add_file(
        &mut self,
        dialect: usize,
        path: &str,
        source: &str,
        globals: &[(String, String)],
    ) {
        self.files
            .insert(path.to_string(), file_key(dialect, path, source, globals));
    }

    /// A support file reads the whole file list. Any change falls back to the whole shard.
    pub(super) fn add_support_file(
        &mut self,
        path: &str,
        source: &str,
        all_paths: &[ProjectRelativePath],
    ) {
        self.support
            .extend(format!("{path}:{source}:{all_paths:?};").into_bytes());
    }
}

struct Job {
    node: Handle<Node>,
    reference: SourceAnchor,
    key: RefKey,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Reuse,
    FileChanged,
    New,
    Dependency,
    Reconstruct,
}

/// Whether the input key of a file equals the key that the memo holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileState {
    Same,
    Changed,
    New,
}

impl BindingEngine {
    fn memo_fingerprint(&self, limits: ResolveLimits, inputs: &Inputs) -> Sig {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        parts.push(format!("{limits:?}").into_bytes());
        parts.push(vec![self.shadow_aware as u8]);
        parts.push(self.pack.as_bytes().to_vec());
        parts.push(format!("{:?}", self.cache_key).into_bytes());
        for dialect in self.languages.iter() {
            parts.push(dialect.source.as_bytes().to_vec());
            parts.push(dialect.path.as_bytes().to_vec());
            parts.push(
                format!(
                    "{}:{}:{}",
                    dialect.grammar.version(),
                    dialect.grammar.node_kind_count(),
                    dialect.grammar.field_count()
                )
                .into_bytes(),
            );
        }
        parts.push(inputs.assets.to_vec());
        parts.push(inputs.support.clone());
        let mut names: Vec<&String> = self.external.iter().collect();
        names.sort();
        parts.push(format!("{names:?}").into_bytes());
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        sha16(&refs)
    }

    /// Resolve with the memo. It gives the bindings that `resolve` gives.
    pub(crate) fn resolve_memo(
        &mut self,
        limits: ResolveLimits,
        threads: usize,
        memo: &ResolveMemo,
        root: &Path,
        shard: Option<&str>,
    ) -> (Vec<RawBinding>, SearchWork) {
        let audit = memo.audit;
        let persist = memo.persist;
        let inputs = self.memo_inputs.take();
        // A stored memo needs the cache file. Without it, search the plain way.
        let (Some(inputs), false) = (inputs, persist && self.cache.is_none()) else {
            return self.resolve(limits, threads);
        };
        let config = StitcherConfig::default()
            .with_shadow_aware_similar_paths(self.shadow_aware)
            .with_limits(StitcherLimits {
                max_work: Some(limits.max_work),
                max_queue_len: Some(limits.max_queue_len),
                max_arena_cells: Some(limits.max_arena_cells),
                max_path_length: None,
            });
        let fingerprint = self.memo_fingerprint(limits, &inputs);
        let shard_key = ShardKey {
            root: root.to_path_buf(),
            pack: self.pack.to_string(),
            shard: shard.map(str::to_string),
        };
        let mut run = ShardRun {
            pack: self.pack.to_string(),
            shard: shard.unwrap_or(".").to_string(),
            ..Default::default()
        };
        // Take the old state of this shard: from the cache file for a stored memo, else from the
        // memory of the session.
        let mut stored = persist.then(|| store::Slot::of(self, root, shard));
        let taken: Option<ShardMemo> = match &mut stored {
            Some(slot) => slot.load(self, &mut run),
            None => memo.inner.lock().unwrap().shards.remove(&shard_key),
        };
        let mut old = match taken {
            None => {
                run.cold = run.fallback.is_none();
                None
            }
            Some(old) if old.fingerprint != fingerprint => {
                run.fallback = Some("inputs changed: whole shard".to_string());
                None
            }
            Some(old) => Some(old),
        };

        // The numbers of the files, and the references to resolve.
        let mut numbers = old.as_ref().map(|o| o.numbers.clone()).unwrap_or_default();
        let mut jobs: Vec<Job> = Vec::new();
        for (file, path) in &self.files {
            let number = numbers.number(path.as_str());
            for node in self.graph.nodes_for_file(*file) {
                if !self.graph[node].is_reference() {
                    continue;
                }
                if let Some(reference) = self.anchor(node, path) {
                    jobs.push(Job {
                        node,
                        reference,
                        key: (number, self.graph[node].id().local_id()),
                    });
                }
            }
        }
        run.refs_total = jobs.len();

        // The files whose input changed.
        let mut file_state: HashMap<u32, FileState> = HashMap::new();
        let mut changed: HashSet<String> = HashSet::new();
        for (name, key) in &inputs.files {
            let state = match old.as_ref().and_then(|o| o.file_keys.get(name)) {
                Some(prior) if prior == key => FileState::Same,
                Some(_) => FileState::Changed,
                None => FileState::New,
            };
            if state != FileState::Same {
                changed.insert(name.clone());
            }
            file_state.insert(numbers.number(name), state);
        }
        let index = PathIndex::build(&self.graph, &self.database);
        let mut persist: Vec<Vec<Option<Sig>>> = index
            .counts
            .iter()
            .map(|&c| vec![None; c as usize])
            .collect();
        if let Some(o) = &mut old {
            for file in self.graph.iter_files() {
                let name = self.graph[file].name();
                if changed.contains(name) {
                    continue;
                }
                if let Some(sigs) = o.path_sigs.remove(name)
                    && sigs.len() == persist[file.as_usize()].len()
                {
                    persist[file.as_usize()] = sigs;
                }
            }
        }
        let mut tables = Tables {
            index,
            persist,
            old: old
                .as_mut()
                .map(|o| std::mem::take(&mut o.stables))
                .unwrap_or_default(),
            changed,
            built: Mutex::new(HashMap::new()),
            numbers: Mutex::new(numbers),
            next_seq: std::sync::atomic::AtomicU64::new(old.as_ref().map_or(1, |o| o.next_seq)),
            interner: Mutex::new(Interner::default()),
        };

        // Validation: replay the probes of each reference on the new database.
        let mut decisions: Vec<Decision> = vec![Decision::New; jobs.len()];
        let mut reconstructed: Vec<Option<RawBinding>> = vec![None; jobs.len()];
        let mut main_caches = SigCaches::new(&tables);
        if let Some(old) = &old {
            let mut current: Vec<Option<Sig>> = vec![None; old.probes.probes.len()];
            let graph = &mut self.graph;
            let partials = &mut self.partials;
            let database = &self.database;
            for (i, job) in jobs.iter().enumerate() {
                match file_state.get(&job.key.0) {
                    Some(FileState::Same) => {}
                    Some(FileState::Changed) => {
                        decisions[i] = Decision::FileChanged;
                        continue;
                    }
                    _ => continue,
                }
                let Some(prior) = old.refs.get(&job.key) else {
                    continue;
                };
                if prior.unreusable {
                    continue;
                }
                let mut same = true;
                for &id in prior.probes.iter() {
                    let now = match current[id as usize] {
                        Some(now) => now,
                        None => {
                            run.probes_replayed += 1;
                            let now = replay(
                                graph,
                                partials,
                                database,
                                &old.probes.probes[id as usize],
                                &mut main_caches,
                            );
                            current[id as usize] = Some(now);
                            now
                        }
                    };
                    if now != old.probes.sigs[id as usize] {
                        same = false;
                        break;
                    }
                }
                decisions[i] = if same {
                    Decision::Reuse
                } else {
                    Decision::Dependency
                };
            }
            // Rebuild the reused bindings now. A failure means a search again.
            for (i, job) in jobs.iter().enumerate() {
                if decisions[i] == Decision::Reuse {
                    let prior = &old.refs[&job.key];
                    match reconstruct(
                        &self.graph,
                        &mut main_caches.view,
                        &self.external,
                        job.node,
                        &job.reference,
                        prior,
                    ) {
                        Some(binding) => reconstructed[i] = Some(binding),
                        None => decisions[i] = Decision::Reconstruct,
                    }
                }
            }
        }
        let mut all_new_sigs = std::mem::take(&mut main_caches.new_sigs);

        // Search again where the memo cannot answer. In audit mode, search every reference.
        let to_run: Vec<usize> = (0..jobs.len())
            .filter(|&i| audit || decisions[i] != Decision::Reuse)
            .collect();
        let fresh = self.run_traced(&jobs, &to_run, config, threads, &tables);
        all_new_sigs.extend(fresh.1);
        let mut fresh: HashMap<usize, (RawBinding, RefMemo)> =
            to_run.iter().copied().zip(fresh.0).collect();

        // Assemble. The reused entries move from the old table to the new one.
        let (mut old_refs, old_probes) = match &mut old {
            Some(o) => (std::mem::take(&mut o.refs), std::mem::take(&mut o.probes)),
            None => (HashMap::new(), ProbeTable::default()),
        };
        let mut interner = std::mem::take(&mut *tables.interner.lock().unwrap());
        let mut remap: Vec<u32> = vec![u32::MAX; old_probes.probes.len()];
        let mut out = Vec::with_capacity(jobs.len());
        let mut cost = SearchWork::default();
        let mut refs: HashMap<RefKey, RefMemo> = HashMap::with_capacity(jobs.len());
        for (i, job) in jobs.iter().enumerate() {
            let decision = decisions[i];
            match decision {
                Decision::Reuse => run.reused += 1,
                Decision::FileChanged => run.stale_file_changed += 1,
                Decision::New => run.stale_new += 1,
                Decision::Dependency => run.stale_dependency += 1,
                Decision::Reconstruct => run.stale_reconstruct += 1,
            }
            let (binding, entry) = if decision == Decision::Reuse {
                let mut prior = old_refs.remove(&job.key).expect("a reused entry");
                let binding = reconstructed[i].take().expect("a rebuilt binding");
                if audit {
                    let (searched, _) = &fresh[&i];
                    if format!("{searched:?}") != format!("{binding:?}") {
                        run.audit_unsound += 1;
                        if run.audit_samples.len() < 8 {
                            run.audit_samples.push(format!(
                                "unsound reuse of {:?} reused={binding:?} fresh={searched:?}",
                                job.key
                            ));
                        }
                    }
                }
                // Move the probes of the entry into the table of this run.
                let mut ids: Vec<u32> = prior
                    .probes
                    .iter()
                    .map(|&old_id| {
                        let slot = &mut remap[old_id as usize];
                        if *slot == u32::MAX {
                            *slot = interner.intern(
                                old_probes.probes[old_id as usize].clone(),
                                old_probes.sigs[old_id as usize],
                            );
                        }
                        *slot
                    })
                    .collect();
                ids.sort_unstable();
                prior.probes = ids.into_boxed_slice();
                (binding, prior)
            } else {
                let (binding, entry) = fresh.remove(&i).expect("a new search");
                let before = old_refs.remove(&job.key);
                if audit && decision == Decision::Dependency {
                    let rebuilt = before.as_ref().and_then(|prior| {
                        reconstruct(
                            &self.graph,
                            &mut main_caches.view,
                            &self.external,
                            job.node,
                            &job.reference,
                            prior,
                        )
                    });
                    match rebuilt {
                        Some(rebuilt) if format!("{rebuilt:?}") == format!("{binding:?}") => {
                            run.audit_unneeded += 1;
                        }
                        _ => run.audit_needed += 1,
                    }
                }
                if let Some((work, _, _)) = entry.counters {
                    run.work_rerun += work;
                }
                (binding, entry)
            };
            if let Some((work, queue, cells)) = entry.counters {
                run.work_total += work;
                cost.record(work, queue, cells);
            }
            refs.insert(job.key, entry);
            out.push(binding);
        }
        drop(old_refs);
        drop(old_probes);
        drop(main_caches);
        let mut persist = std::mem::take(&mut tables.persist);
        for (file, ordinal, sig) in all_new_sigs {
            persist[file as usize][ordinal as usize] = Some(sig);
        }
        let path_sigs: HashMap<String, Vec<Option<Sig>>> = self
            .graph
            .iter_files()
            .map(|f| {
                (
                    self.graph[f].name().to_string(),
                    std::mem::take(&mut persist[f.as_usize()]),
                )
            })
            .collect();
        let Tables {
            old: old_tables,
            built,
            numbers,
            next_seq,
            ..
        } = tables;
        let mut stables = old_tables;
        stables.extend(built.into_inner().unwrap());
        // Drop the tables of the files that left the shard. The assets stay: the graph has them.
        stables.retain(|name, _| self.graph.get_file(name).is_some());
        let mut state = ShardMemo {
            fingerprint,
            file_keys: inputs.files,
            refs,
            probes: interner.table,
            stables,
            numbers: numbers.into_inner().unwrap(),
            next_seq: next_seq.load(std::sync::atomic::Ordering::Relaxed),
            path_sigs,
            epoch: 0,
        };
        match &stored {
            Some(slot) => slot.save(self, state, &mut run),
            None => {
                let mut inner = memo.inner.lock().unwrap();
                state.epoch = inner.epoch;
                inner.shards.insert(shard_key, state);
            }
        }
        memo.inner.lock().unwrap().runs.push(run);
        (out, cost)
    }

    /// Run the traced search for the jobs at `indexes`, on `threads` threads.
    #[allow(clippy::too_many_arguments)]
    fn run_traced(
        &mut self,
        jobs: &[Job],
        indexes: &[usize],
        config: StitcherConfig,
        threads: usize,
        tables: &Tables,
    ) -> Traced {
        let graph = &self.graph;
        let database = &self.database;
        let external = &self.external;
        if threads <= 1 || indexes.len() < 2 {
            let partials = &mut self.partials;
            let mut caches = SigCaches::new(tables);
            let out = indexes
                .iter()
                .map(|&i| {
                    resolve_traced(
                        graph,
                        partials,
                        database,
                        external,
                        config,
                        jobs[i].node,
                        jobs[i].reference.clone(),
                        &mut caches,
                    )
                })
                .collect();
            return (out, std::mem::take(&mut caches.new_sigs));
        }
        let frozen = std::mem::replace(&mut self.partials, PartialPaths::new()).freeze();
        const CHUNK: usize = 16;
        let next = AtomicUsize::new(0);
        let shared = &frozen;
        let work = || {
            let mut partials = shared.overlay();
            let mut caches = SigCaches::new(tables);
            let mut mine = Vec::new();
            loop {
                let start = next.fetch_add(CHUNK, Ordering::Relaxed);
                if start >= indexes.len() {
                    break;
                }
                for (n, &i) in indexes.iter().enumerate().skip(start).take(CHUNK) {
                    let one = resolve_traced(
                        graph,
                        &mut partials,
                        database,
                        external,
                        config,
                        jobs[i].node,
                        jobs[i].reference.clone(),
                        &mut caches,
                    );
                    mine.push((n, one));
                }
            }
            (mine, std::mem::take(&mut caches.new_sigs))
        };
        type Part = (Vec<(usize, (RawBinding, RefMemo))>, Vec<(u32, u32, Sig)>);
        let parts: Vec<Part> = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..threads {
                let builder =
                    std::thread::Builder::new().stack_size(crate::schedule::WORKER_STACK_BYTES);
                match builder.spawn_scoped(scope, work) {
                    Ok(worker) => workers.push(worker),
                    Err(_) => break,
                }
            }
            if workers.is_empty() {
                return vec![work()];
            }
            workers
                .into_iter()
                .map(|w| w.join().expect("a resolve thread panicked"))
                .collect()
        });
        let mut slots: Vec<Option<(RawBinding, RefMemo)>> = Vec::new();
        slots.resize_with(indexes.len(), || None);
        let mut new_sigs = Vec::new();
        for (mine, ns) in parts {
            new_sigs.extend(ns);
            for (n, one) in mine {
                slots[n] = Some(one);
            }
        }
        self.partials = match FrozenPartialPaths::thaw(frozen) {
            Ok(partials) => partials,
            Err(_) => unreachable!("every overlay has dropped"),
        };
        (
            slots
                .into_iter()
                .map(|s| s.expect("every search has a result"))
                .collect(),
            new_sigs,
        )
    }
}

/// Run one recorded probe again on the current database and sign the answer.
fn replay(
    graph: &mut StackGraph,
    partials: &mut PartialPaths,
    database: &Database,
    probe: &Probe,
    caches: &mut SigCaches,
) -> Sig {
    let mut found: Vec<Handle<PartialPath>> = Vec::new();
    match probe {
        Probe::Root { symbols, var } => {
            let mut stack = if *var {
                PartialSymbolStack::from_variable(SymbolStackVariable::new(1).unwrap())
            } else {
                PartialSymbolStack::empty()
            };
            for name in symbols.iter().rev() {
                let symbol = graph.add_symbol(name.as_str());
                stack.push_front(
                    partials,
                    PartialScopedSymbol {
                        symbol,
                        scopes: ControlledOption::none(),
                    },
                );
            }
            database.find_candidate_partial_paths_from_root(
                graph,
                partials,
                Some(stack),
                &mut found,
            );
        }
        Probe::Node(key) => match caches.view.key_node(graph, *key) {
            Some(node) => {
                database.find_candidate_partial_paths_from_node(graph, partials, node, &mut found)
            }
            None => return MISSING,
        },
        Probe::Degree(key) => {
            return match caches.view.key_node(graph, *key) {
                Some(node) => degree_sig(database.get_incoming_path_degree(node)),
                None => MISSING,
            };
        }
    }
    list_sig(graph, partials, database, &found, caches)
}
