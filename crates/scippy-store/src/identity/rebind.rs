//! The rebinding engine: give each declaration of a new run an old entity id or a new id.
//!
//! It reads the canonical [`Snapshot`].
//!
//! The engine is generic over the family of the entities. A family supplies its items (the
//! declarations of the new run), and its tier list. The code family has tiers T1, T1h, T2f, T2,
//! T3, T4, T5, then the parameters. The note family (section 7 of the design) binds the notes
//! first: T1, T1h, T2 for a note whose key changed with its path, and M2. Then it binds the
//! headings and blocks of the notes: the duplicate group rule, T1, T1h, M3, M4, and M5.
//!
//! Both families bind in one transaction.

pub(super) mod apply;
mod input;
mod tiers;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

use rusqlite::{Transaction, TransactionBehavior};
use scippy_model::Snapshot;

use self::input::Input;
use super::{EntityKind, Family, IdSource, IdentityStore, META_BOUND_INPUT_DIGEST, META_ROOT_KEY};
use crate::StoreError;
use crate::schema::storage;

/// The smallest `body_tokens` that lets a body digest bind (tiers T4 and T5), when the caller
/// does not choose one. A body below this size is too short to tell two declarations apart.
pub const MIN_BODY_TOKENS: i64 = 10;

/// An unannotated orphan goes after this many rebindings.
pub(crate) const ORPHAN_GC_PUBLISHES: usize = 100;

/// The `meta` key of the digests of the most recent rebindings, one per line.
const META_RECENT_DIGESTS: &str = "recent_digests";

/// The `meta` key of the items digest of a family.
fn items_meta_key(family: Family) -> &'static str {
    match family {
        Family::Code => "bound_items_digest",
        Family::Note => "bound_items_digest_note",
    }
}

/// Make the next bind run, also when no declaration changes: a review changed what can bind.
pub(super) fn bind_again(tx: &Transaction<'_>) -> Result<(), StoreError> {
    for family in [Family::Code, Family::Note] {
        tx.execute("DELETE FROM meta WHERE key = ?1", [items_meta_key(family)])
            .map_err(storage)?;
    }
    Ok(())
}

/// The separator of the parts of a compound key in memory.
const SEP: char = '\u{1f}';

// ---- Keys ----

/// The identity key of a code declaration: the SCIP symbol with the package version removed.
///
/// The version field becomes `.`, the SCIP text for an empty field. A local symbol and a text
/// that is not a symbol give `None`.
pub(crate) fn symbol_key(symbol: &str) -> Option<String> {
    if symbol.starts_with("local ") {
        return None;
    }
    let bytes = symbol.as_bytes();
    let mut at = 0;
    let mut version = (0, 0);
    for field in 0..4 {
        let start = at;
        while at < bytes.len() {
            if bytes[at] == b' ' {
                // A double space is a space inside a field.
                if bytes.get(at + 1) == Some(&b' ') {
                    at += 2;
                    continue;
                }
                break;
            }
            at += 1;
        }
        if field == 3 {
            version = (start, at);
        } else if at >= bytes.len() {
            return None;
        }
        at += 1;
    }
    Some(format!("{}.{}", &symbol[..version.0], &symbol[version.1..]))
}

/// The identity key of a child: the entity id of the parent and the name of the child.
pub(crate) fn child_key(parent_id: &str, name: &str) -> String {
    format!("{parent_id}/{name}")
}

/// The entity kind of a SCIP kind name.
pub(crate) fn entity_kind(scip_kind: &str) -> EntityKind {
    match scip_kind {
        "Module" => EntityKind::Module,
        "Class" | "Interface" | "Enum" | "TypeAlias" | "Namespace" => EntityKind::Class,
        "Function" => EntityKind::Function,
        "Method" => EntityKind::Method,
        "Parameter" => EntityKind::Parameter,
        _ => EntityKind::Variable,
    }
}

/// The identity key of a note: `id:<external id>`, else `path:<path>`.
pub(crate) fn note_key(external_id: Option<&str>, path: &str) -> String {
    match external_id {
        Some(id) => format!("id:{id}"),
        None => format!("path:{path}"),
    }
}

/// The part of the key of a heading below the key of its note: the version 2 locator of concept
/// section 10.2. It holds the count of the ancestors, then the byte length and the text of each
/// ancestor and of the heading, then the ordinal among equal siblings:
/// `h2:<n>:<len>:<ancestor 1>…<len>:<ancestor n><len>:<text>#<ordinal>`.
///
/// Each component has its length, so no text can fake a component boundary. Different component
/// sequences give different locators. The ordinal is the last `#` segment.
pub(crate) fn heading_suffix(ancestors: &[String], text: &str, ordinal: u32) -> String {
    let mut out = format!("h2:{}:", ancestors.len());
    for part in ancestors.iter().map(String::as_str).chain([text]) {
        let _ = write!(out, "{}:{part}", part.len());
    }
    let _ = write!(out, "#{ordinal}");
    out
}

/// The part of the key of a block below the key of its note.
pub(crate) fn block_suffix(block_id: &str) -> String {
    format!("^{block_id}")
}

/// The indexed files of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousFiles {
    /// The digest of the facts input of that run.
    pub input_digest: String,
    /// The path of each indexed file, with its `sha256`.
    pub files: BTreeMap<String, String>,
}

/// What one binding pass reads besides the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BindOptions {
    /// The digest of the facts input of the new run.
    pub input_digest: String,
    /// The files of the previous run, when the caller knows them. Tier T2f reads them to pair
    /// a renamed file, and only when the store is bound to the input of that run. `None`
    /// leaves the probe only.
    pub previous: Option<PreviousFiles>,
    /// The smallest body that a body digest can bind.
    pub min_body_tokens: i64,
    /// The key of the project root. The store belongs to the first one, and a run of another
    /// root is refused. `None` skips the test.
    pub root_key: Option<String>,
    /// Give the store to `root_key` when it belongs to another root. The data stays.
    pub replace_root_set: bool,
}

impl BindOptions {
    /// The options of a run with no knowledge of the previous files.
    pub fn new(input_digest: impl Into<String>) -> Self {
        Self {
            input_digest: input_digest.into(),
            previous: None,
            min_body_tokens: MIN_BODY_TOKENS,
            root_key: None,
            replace_root_set: false,
        }
    }
}

impl Default for BindOptions {
    fn default() -> Self {
        Self::new(String::new())
    }
}

/// What one binding pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BindReport {
    /// The store was already bound to this input. Nothing ran.
    pub skipped: bool,
    /// The entities that each tier bound, by the text of the tier.
    pub bound: BTreeMap<&'static str, usize>,
    /// The ids that the run minted.
    pub minted: usize,
    /// The old entities that the run left `ambiguous`.
    pub ambiguous: usize,
    /// The old entities that the run left `orphaned`.
    pub orphaned: usize,
    /// The old entities of the pool that the run deleted (unannotated old orphans).
    pub collected: usize,
}

impl BindReport {
    /// The number of entities that the tiers bound.
    pub fn bound_total(&self) -> usize {
        self.bound.values().sum()
    }

    /// Add the counts of the report of another family.
    pub fn merge(&mut self, other: BindReport) {
        self.skipped &= other.skipped;
        for (tier, n) in other.bound {
            *self.bound.entry(tier).or_default() += n;
        }
        self.minted += other.minted;
        self.ambiguous += other.ambiguous;
        self.orphaned += other.orphaned;
        self.collected += other.collected;
    }
}

// ---- The entry point ----

/// Bind a store to a root set, or refuse a store that holds another one.
fn guard_root_set(tx: &Transaction<'_>, key: &str, replace: bool) -> Result<(), StoreError> {
    match apply::meta(tx, META_ROOT_KEY)? {
        Some(stored) if stored == key => Ok(()),
        Some(stored) if !replace => Err(StoreError::RootSetMismatch {
            stored,
            requested: key.into(),
        }),
        _ => apply::set_meta(tx, META_ROOT_KEY, key),
    }
}

impl IdentityStore {
    /// Bind the declarations of `snapshot` to durable entity ids, in one transaction. A stop at
    /// any point leaves the store as it was.
    ///
    /// An entity that no tier binds keeps its row, as `ambiguous` or `orphaned`. A declaration
    /// that no entity claims gets a new id. The pass is skipped when the store is bound to this
    /// input and to these declarations.
    pub fn bind(
        &mut self,
        snapshot: &Snapshot,
        options: &BindOptions,
        ids: &dyn IdSource,
    ) -> Result<BindReport, StoreError> {
        let mut code = Input::code(snapshot, options);
        let notes = Input::notes(snapshot, options);
        self.db.set_prepared_statement_cache_capacity(64);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        if let Some(key) = &options.root_key {
            guard_root_set(&tx, key, options.replace_root_set)?;
        }
        // The input digest does not cover the package version, which is in each symbol. The
        // items digests do, so a version-only bump rebinds.
        let digest = options.input_digest.as_str();
        let bound = apply::meta(&tx, META_BOUND_INPUT_DIGEST)?;
        // The previous files tell what changed only for the run that the store is bound to.
        code.old_files = options
            .previous
            .as_ref()
            .filter(|p| bound.as_deref() == Some(p.input_digest.as_str()))
            .map(|p| p.files.clone());
        let mut same = bound.as_deref() == Some(digest);
        for input in [&code, &notes] {
            same = same
                && apply::meta(&tx, items_meta_key(input.family))?.as_deref()
                    == Some(input.items_digest().as_str());
        }
        let report = if same {
            BindReport {
                skipped: true,
                ..BindReport::default()
            }
        } else {
            let min = options.min_body_tokens;
            let mut report = apply::rebind_in(&tx, &code, ids, min)?;
            report.merge(apply::rebind_in(&tx, &notes, ids, min)?);
            apply::set_meta(&tx, META_BOUND_INPUT_DIGEST, digest)?;
            report
        };
        tx.commit().map_err(storage)?;
        Ok(report)
    }
}
