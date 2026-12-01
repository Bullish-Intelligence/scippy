//! The memo of a shard in the graph cache file.
//!
//! One row holds the memo of one root, pack, and shard. The row is a generation number and a
//! compressed `Stored` value. [`Slot::load`] never trusts a row: any failure gives `None`, and
//! the shard then searches every reference again. [`Slot::save`] replaces the row in one
//! transaction.

use super::*;
use crate::cache::{decode_value, encode_value};

/// Bump it when `Stored` changes. A row of another format is a cold start.
const FORMAT: u32 = 1;

/// The memo of one shard, as the row holds it. It owns its data, so a save moves the tables of a
/// [`ShardMemo`] into it and copies nothing but the shared file tables.
#[derive(bincode::Encode, bincode::Decode)]
struct Stored {
    format: u32,
    /// The root, the pack, and the shard. A row for another shard is a cold start.
    identity: String,
    fingerprint: Sig,
    file_keys: Vec<(String, Sig)>,
    refs: Vec<(u32, u32, RefMemo)>,
    probes: Vec<Probe>,
    sigs: Vec<Sig>,
    stables: Vec<StoredStable>,
    /// The name of each file number. Number 0 is unused.
    names: Vec<String>,
    next_seq: u64,
    path_sigs: Vec<(String, Vec<Option<Sig>>)>,
}

#[derive(bincode::Encode, bincode::Decode)]
struct StoredStable {
    name: String,
    ids: Vec<u32>,
    desc: Vec<u64>,
    stable: Vec<NodeKey>,
}

impl Stored {
    fn of(state: ShardMemo, identity: String) -> Self {
        let ShardMemo {
            fingerprint,
            file_keys,
            refs,
            probes,
            stables,
            numbers,
            next_seq,
            path_sigs,
            epoch: _,
        } = state;
        Self {
            format: FORMAT,
            identity,
            fingerprint,
            file_keys: file_keys.into_iter().collect(),
            refs: refs
                .into_iter()
                .map(|((file, node), entry)| (file, node, entry))
                .collect(),
            probes: probes.probes,
            sigs: probes.sigs,
            stables: stables
                .into_iter()
                .map(|(name, table)| match Arc::try_unwrap(table) {
                    Ok(t) => StoredStable {
                        name,
                        ids: t.ids,
                        desc: t.desc,
                        stable: t.stable,
                    },
                    Err(shared) => StoredStable {
                        name,
                        ids: shared.ids.clone(),
                        desc: shared.desc.clone(),
                        stable: shared.stable.clone(),
                    },
                })
                .collect(),
            names: numbers.names,
            next_seq,
            path_sigs: path_sigs.into_iter().collect(),
        }
    }

    /// Check the sizes of the tables, and rebuild the state. `None` means the row is unusable.
    fn into_state(self, identity: &str) -> Result<ShardMemo, String> {
        if self.format != FORMAT {
            return Err(format!("format {} is not {FORMAT}", self.format));
        }
        if self.identity != identity {
            return Err("the row belongs to another shard".to_string());
        }
        if self.probes.len() != self.sigs.len() {
            return Err("the probe table is torn".to_string());
        }
        if !self.names.is_empty() && !self.names[0].is_empty() {
            return Err("the file numbers are damaged".to_string());
        }
        let probes = self.probes.len();
        let files = self.names.len() as u64;
        let mut refs = HashMap::with_capacity(self.refs.len());
        for (file, node, entry) in self.refs {
            if u64::from(file) >= files || entry.probes.iter().any(|&p| p as usize >= probes) {
                return Err("a reference names a missing file or probe".to_string());
            }
            refs.insert((file, node), entry);
        }
        let mut stables = HashMap::with_capacity(self.stables.len());
        for t in self.stables {
            if t.ids.len() != t.desc.len() || t.ids.len() != t.stable.len() {
                return Err(format!("the node table of {} is torn", t.name));
            }
            let mut by_key: Vec<(NodeKey, u32)> = t
                .stable
                .iter()
                .copied()
                .zip(t.ids.iter().copied())
                .collect();
            by_key.sort_unstable();
            stables.insert(
                t.name,
                Arc::new(FileStable {
                    ids: t.ids,
                    desc: t.desc,
                    stable: t.stable,
                    by_key,
                }),
            );
        }
        let by_name = self
            .names
            .iter()
            .enumerate()
            .skip(1)
            .map(|(n, name)| (name.clone(), n as u32))
            .collect();
        Ok(ShardMemo {
            fingerprint: self.fingerprint,
            file_keys: self.file_keys.into_iter().collect(),
            refs,
            probes: ProbeTable {
                probes: self.probes,
                sigs: self.sigs,
            },
            stables,
            numbers: FileNumbers {
                by_name,
                names: self.names,
            },
            next_seq: self.next_seq,
            path_sigs: self.path_sigs.into_iter().collect(),
            epoch: 0,
        })
    }
}

/// The row of one shard.
pub(super) struct Slot {
    key: String,
    owner: String,
    identity: String,
    /// The generation of the row that `load` read. Zero when there was none.
    generation: u64,
    /// The cache file failed, so `save` writes nothing.
    broken: bool,
}

impl Slot {
    pub(super) fn of(engine: &BindingEngine, root: &Path, shard: Option<&str>) -> Self {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let root = root.to_string_lossy();
        let cache = engine
            .cache
            .as_ref()
            .expect("a stored memo needs the cache");
        let (key, owner) = cache.memo_key(&root, engine.pack, shard);
        Self {
            key,
            owner,
            identity: format!("{root}\0{}\0{}", engine.pack, shard.unwrap_or(".")),
            generation: 0,
            broken: false,
        }
    }

    /// Read the row. Any failure is `None`, and a row that exists but fails a check is noted in
    /// `run.fallback`.
    pub(super) fn load(&mut self, engine: &BindingEngine, run: &mut ShardRun) -> Option<ShardMemo> {
        let cache = engine.cache.as_ref()?;
        let (generation, bytes) = match cache.get_versioned(&self.key) {
            Ok(Some(row)) => row,
            Ok(None) => return None,
            Err(error) => {
                engine.gate.fail(&error);
                self.broken = true;
                return None;
            }
        };
        self.generation = generation;
        run.loaded_generation = generation;
        let decoded =
            decode_value::<Stored>(&bytes).and_then(|stored| stored.into_state(&self.identity));
        match decoded {
            Ok(state) => Some(state),
            Err(why) => {
                run.fallback = Some(format!("the stored memo is unusable: {why}"));
                None
            }
        }
    }

    /// Replace the row with the state of this run. A failure of the file turns the cache off. A
    /// failure to encode leaves the old row and costs only a cold start later.
    pub(super) fn save(&self, engine: &BindingEngine, state: ShardMemo, run: &mut ShardRun) {
        let Some(cache) = engine.cache.as_ref() else {
            return;
        };
        if self.broken || !engine.gate.is_on() {
            return;
        }
        let Ok(bytes) = encode_value(&Stored::of(state, self.identity.clone())) else {
            return;
        };
        match cache.put_versioned(&self.key, &self.owner, self.generation + 1, &bytes) {
            Ok(written) => run.saved = written,
            Err(error) => engine.gate.fail(&error),
        }
    }
}
