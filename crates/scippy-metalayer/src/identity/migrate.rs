//! The migration from identity store version 1 to version 2: heading locators of concept 10.3.
//!
//! Version 1 joined the ancestors and the text of a heading with `/`, so `A/B > C` and
//! `A > B > C` had one key. Version 2 gives each component its length (`heading_suffix`).
//! The migration rewrites the key of each heading locator. It never changes an entity id, and it
//! never moves or copies an annotation. It runs in the transaction of the open.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Transaction, params};
use scippy_core::ScippyError;

use super::split_container;
use crate::rebind::{child_key, heading_suffix};
use crate::schema::storage;

/// The most `/` characters in the part of a veto key that the migration splits. A key with more
/// stays as it is, and its entity gets an `ambiguous` outcome. Each `/` doubles the splits.
const MAX_VETO_SLASHES: usize = 12;

/// One heading locator row of a version 1 store.
struct Row {
    entity_id: String,
    seq: i64,
    key: String,
    name: String,
    container: String,
    input_digest: String,
    parent_id: Option<String>,
}

/// The ordinal after the last `#` of a version 1 key, in the form that version 1 wrote.
fn ordinal_of(key: &str) -> Option<(&str, u32)> {
    let (head, digits) = key.rsplit_once('#')?;
    let ordinal: u32 = digits.parse().ok()?;
    (ordinal.to_string() == digits).then_some((head, ordinal))
}

/// The version 2 key of a heading locator row, or `None` when the row is not a version 1 key.
///
/// The row is parseable when its key equals the version 1 form of its parent, container, name,
/// and ordinal.
fn new_key(row: &Row) -> Option<String> {
    let parent = row.parent_id.as_deref()?;
    let (_, ordinal) = ordinal_of(&row.key)?;
    let ancestors: Vec<String> = split_container(&row.container)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let old = format!("{parent}/{}/{}#{ordinal}", ancestors.join("/"), row.name);
    (old == row.key).then(|| child_key(parent, &heading_suffix(&ancestors, &row.name, ordinal)))
}

/// The version 2 keys of every component split of an old key that no locator row holds.
///
/// The old key is `<note id>/<ancestors joined by />/<text>#<ordinal>`. A `/` in a component hides
/// the boundaries, so the function lists each choice of boundaries. The ancestors may also be
/// empty. An extra veto only blocks a binding.
fn split_keys(old: &str) -> Option<Vec<String>> {
    let (head, ordinal) = ordinal_of(old)?;
    let (parent, rest) = head.split_once('/')?;
    let slashes: Vec<usize> = rest.match_indices('/').map(|(at, _)| at).collect();
    if parent.is_empty() || slashes.is_empty() || slashes.len() > MAX_VETO_SLASHES {
        return None;
    }
    let mut keys = Vec::new();
    for mask in 1_u32..(1 << slashes.len()) {
        let mut parts: Vec<String> = Vec::new();
        let mut from = 0;
        for (i, &at) in slashes.iter().enumerate() {
            if mask & (1 << i) != 0 {
                parts.push(rest[from..at].to_owned());
                from = at + 1;
            }
        }
        let text = rest[from..].to_owned();
        keys.push(child_key(parent, &heading_suffix(&parts, &text, ordinal)));
    }
    if let Some(text) = rest.strip_prefix('/') {
        keys.push(child_key(parent, &heading_suffix(&[], text, ordinal)));
    }
    Some(keys)
}

/// Record an `ambiguous` outcome for review. An entity that has an outcome keeps it.
fn flag_ambiguous(tx: &Transaction<'_>, entity_id: &str, since: &str) -> Result<(), ScippyError> {
    tx.execute(
        "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
         VALUES (?1, 'ambiguous', NULL, NULL, ?2) ON CONFLICT(entity_id) DO NOTHING",
        params![entity_id, since],
    )
    .map_err(storage)?;
    Ok(())
}

/// Rewrite the candidates of each ambiguous heading outcome with the translation of the locator
/// keys.
///
/// An old key that two locator rows hold with different new keys gives both new keys. A candidate
/// that no locator row translates keeps its old key. No later step can bind it, and the entity
/// stays `ambiguous` for review, as for any other row that the migration cannot translate.
fn translate_candidates(
    tx: &Transaction<'_>,
    translation: &BTreeMap<String, BTreeSet<String>>,
) -> Result<(), ScippyError> {
    let rows: Vec<(String, String)> = {
        let mut statement = tx
            .prepare(
                "SELECT o.entity_id, o.candidates FROM outcome o JOIN entity e ON e.id = o.entity_id
                 WHERE e.kind = 'heading' AND o.outcome = 'ambiguous' AND o.candidates IS NOT NULL
                 ORDER BY o.entity_id",
            )
            .map_err(storage)?;
        let found = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(storage)?;
        found.collect::<Result<_, _>>().map_err(storage)?
    };
    for (entity_id, text) in rows {
        let old: Vec<String> = serde_json::from_str(&text)
            .map_err(|e| ScippyError::Storage(format!("bad candidates: {e}")))?;
        let mut new: BTreeSet<String> = BTreeSet::new();
        for key in old {
            match translation.get(&key) {
                Some(keys) => new.extend(keys.iter().cloned()),
                None => {
                    new.insert(key);
                }
            }
        }
        let text = serde_json::to_string(&new.into_iter().collect::<Vec<_>>())
            .map_err(|e| ScippyError::Storage(format!("bad candidates: {e}")))?;
        tx.execute(
            "UPDATE outcome SET candidates = ?2 WHERE entity_id = ?1",
            params![entity_id, text],
        )
        .map_err(storage)?;
    }
    Ok(())
}

/// The migration of entry 0: no store of version 0 has data to keep.
pub(crate) fn no_version_0(_: &Transaction<'_>) -> Result<(), ScippyError> {
    Err(ScippyError::Storage(
        "no migration from identity store version 0".into(),
    ))
}

/// The migration of entry 1 of `MIGRATIONS`: version 1 to version 2.
pub(crate) fn heading_locators_v2(tx: &Transaction<'_>) -> Result<(), ScippyError> {
    let rows: Vec<Row> = {
        let mut statement = tx
            .prepare(
                "SELECT l.entity_id, l.seq, l.key, l.name, l.container, l.input_digest, e.parent_id
                 FROM locator l JOIN entity e ON e.id = l.entity_id
                 WHERE e.kind = 'heading' ORDER BY l.entity_id, l.seq",
            )
            .map_err(storage)?;
        let found = statement
            .query_map([], |r| {
                Ok(Row {
                    entity_id: r.get(0)?,
                    seq: r.get(1)?,
                    key: r.get(2)?,
                    name: r.get(3)?,
                    container: r.get(4)?,
                    input_digest: r.get(5)?,
                    parent_id: r.get(6)?,
                })
            })
            .map_err(storage)?;
        found.collect::<Result<_, _>>().map_err(storage)?
    };

    // Rewrite each locator at every seq. The old key leads to its new keys: two rows with one old
    // key can have two new keys, because the old key lost the component boundaries.
    let mut translation: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in &rows {
        match new_key(row) {
            Some(key) => {
                tx.execute(
                    "UPDATE locator SET key = ?3 WHERE entity_id = ?1 AND seq = ?2",
                    params![row.entity_id, row.seq, key],
                )
                .map_err(storage)?;
                translation.entry(row.key.clone()).or_default().insert(key);
            }
            None => flag_ambiguous(tx, &row.entity_id, &row.input_digest)?,
        }
    }

    // Translate the candidates of the ambiguous headings. A candidate is the key of an item of the
    // note, and an entity of that item holds the key as its locator. The locators are rewritten,
    // so the candidate follows the same translation as a locator key.
    translate_candidates(tx, &translation)?;

    // Translate the vetoes of the headings.
    let vetoes: Vec<(String, String)> = {
        let mut statement = tx
            .prepare(
                "SELECT v.entity_id, v.key FROM veto v JOIN entity e ON e.id = v.entity_id
                 WHERE e.kind = 'heading' ORDER BY v.entity_id, v.key",
            )
            .map_err(storage)?;
        let found = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(storage)?;
        found.collect::<Result<_, _>>().map_err(storage)?
    };
    for (entity_id, old) in vetoes {
        let keys: Option<Vec<String>> = match translation.get(&old) {
            Some(keys) => Some(keys.iter().cloned().collect()),
            None => split_keys(&old),
        };
        let Some(keys) = keys else {
            let since: Option<String> = tx
                .query_row(
                    "SELECT input_digest FROM locator WHERE entity_id = ?1 ORDER BY seq LIMIT 1",
                    [&entity_id],
                    |r| r.get(0),
                )
                .ok();
            flag_ambiguous(tx, &entity_id, since.as_deref().unwrap_or(""))?;
            continue;
        };
        tx.execute(
            "DELETE FROM veto WHERE entity_id = ?1 AND key = ?2",
            params![entity_id, old],
        )
        .map_err(storage)?;
        for key in keys {
            tx.execute(
                "INSERT OR IGNORE INTO veto (entity_id, key) VALUES (?1, ?2)",
                params![entity_id, key],
            )
            .map_err(storage)?;
        }
    }
    Ok(())
}
