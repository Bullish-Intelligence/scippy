//! The read of the old entities, the writes of one family, and its bookkeeping.

use rusqlite::{OptionalExtension, Transaction, params};

use super::input::{Input, Item};
use super::tiers::{Old, Older, Pool};
use super::*;
use crate::identity::{BindOutcome, Locator, OutcomeRow, Tier, push_locator_in};

// ---- Loading ----

fn parse_outcome(
    entity_id: String,
    outcome: String,
    tier: Option<String>,
    candidates: Option<String>,
    since_digest: String,
) -> Result<OutcomeRow, StoreError> {
    let outcome = BindOutcome::parse(&outcome)
        .ok_or_else(|| StoreError::Storage(format!("unknown outcome {outcome:?}")))?;
    let tier = match tier {
        Some(text) => Some(
            Tier::parse(&text)
                .ok_or_else(|| StoreError::Storage(format!("unknown tier {text:?}")))?,
        ),
        None => None,
    };
    let candidates = match candidates {
        Some(text) => serde_json::from_str(&text)
            .map_err(|e| StoreError::Storage(format!("bad candidates: {e}")))?,
        None => Vec::new(),
    };
    Ok(OutcomeRow {
        entity_id,
        outcome,
        tier,
        candidates,
        since_digest,
    })
}

fn load_olds(tx: &Transaction<'_>, family: Family) -> Result<Vec<Old>, StoreError> {
    let family = family.as_str();
    let mut entities: Vec<(String, String, Option<String>)> = {
        let mut st = tx
            .prepare("SELECT id, kind, parent_id FROM entity WHERE family = ?1 ORDER BY id")
            .map_err(storage)?;
        let rows = st
            .query_map([family], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(storage)?;
        rows.collect::<Result<_, _>>().map_err(storage)?
    };
    let mut current: HashMap<String, Locator> = HashMap::new();
    let mut older: HashMap<String, Vec<Older>> = HashMap::new();
    {
        let mut st = tx
            .prepare(
                "SELECT l.entity_id, l.seq, l.key, l.symbol, l.path, l.kind, l.name, l.container,
                        l.sig_digest, l.body_digest, l.body_tokens, l.input_digest
                 FROM locator l JOIN entity e ON e.id = l.entity_id
                 WHERE e.family = ?1 ORDER BY l.entity_id, l.seq",
            )
            .map_err(storage)?;
        let mut rows = st.query([family]).map_err(storage)?;
        while let Some(r) = rows.next().map_err(storage)? {
            let locator = Locator {
                entity_id: r.get(0).map_err(storage)?,
                seq: r.get(1).map_err(storage)?,
                key: r.get(2).map_err(storage)?,
                symbol: r.get(3).map_err(storage)?,
                path: r.get(4).map_err(storage)?,
                kind: r.get(5).map_err(storage)?,
                name: r.get(6).map_err(storage)?,
                container: r.get(7).map_err(storage)?,
                sig_digest: r.get(8).map_err(storage)?,
                body_digest: r.get(9).map_err(storage)?,
                body_tokens: r.get(10).map_err(storage)?,
                input_digest: r.get(11).map_err(storage)?,
            };
            if locator.seq == 0 {
                current.insert(locator.entity_id.clone(), locator);
            } else {
                older
                    .entry(locator.entity_id.clone())
                    .or_default()
                    .push(Older {
                        key: locator.key,
                        body_digest: locator.body_digest,
                    });
            }
        }
    }
    let mut outcomes: HashMap<String, OutcomeRow> = HashMap::new();
    {
        let mut st = tx
            .prepare(
                "SELECT o.entity_id, o.outcome, o.tier, o.candidates, o.since_digest
                 FROM outcome o JOIN entity e ON e.id = o.entity_id WHERE e.family = ?1",
            )
            .map_err(storage)?;
        let rows = st
            .query_map([family], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(storage)?;
        for row in rows {
            let (id, outcome, tier, candidates, since): (String, String, _, _, String) =
                row.map_err(storage)?;
            outcomes.insert(
                id.clone(),
                parse_outcome(id, outcome, tier, candidates, since)?,
            );
        }
    }
    let mut olds = Vec::with_capacity(entities.len());
    for (id, kind, parent_id) in entities.drain(..) {
        let Some(cur) = current.remove(&id) else {
            continue;
        };
        let Some(kind) = EntityKind::parse(&kind) else {
            return Err(StoreError::Storage(format!("unknown entity kind {kind:?}")));
        };
        olds.push(Old {
            older: older.remove(&id).unwrap_or_default(),
            outcome: outcomes.remove(&id),
            id,
            kind,
            parent_id,
            cur,
        });
    }
    Ok(olds)
}

fn load_vetoes(tx: &Transaction<'_>) -> Result<HashMap<String, HashSet<String>>, StoreError> {
    let mut st = tx
        .prepare("SELECT entity_id, key FROM veto")
        .map_err(storage)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(storage)?;
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    for row in rows {
        let (id, key) = row.map_err(storage)?;
        out.entry(id).or_default().insert(key);
    }
    Ok(out)
}

/// The entities that hold an annotation.
fn annotated(tx: &Transaction<'_>) -> Result<HashSet<String>, StoreError> {
    let mut st = tx
        .prepare("SELECT DISTINCT entity_id FROM annotation")
        .map_err(storage)?;
    let rows = st.query_map([], |r| r.get(0)).map_err(storage)?;
    rows.collect::<Result<_, _>>().map_err(storage)
}

// ---- Writing ----

fn locator_of(entity_id: &str, item: &Item, key: &str, digest: &str) -> Locator {
    Locator {
        entity_id: entity_id.into(),
        seq: 0,
        key: key.into(),
        symbol: item.symbol.clone(),
        path: item.path.clone(),
        kind: item.kind.as_str().into(),
        name: item.name.clone(),
        container: item.container.clone(),
        sig_digest: item.sig_digest.clone(),
        body_digest: item.body_digest.clone(),
        body_tokens: item.body_tokens,
        input_digest: digest.into(),
    }
}

fn insert_locator(tx: &Transaction<'_>, l: &Locator) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO locator (entity_id, seq, key, symbol, path, kind, name, container,
                              sig_digest, body_digest, body_tokens, input_digest)
         VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .and_then(|mut st| {
        st.execute(params![
            l.entity_id,
            l.key,
            l.symbol,
            l.path,
            l.kind,
            l.name,
            l.container,
            l.sig_digest,
            l.body_digest,
            l.body_tokens,
            l.input_digest
        ])
    })
    .map_err(storage)?;
    Ok(())
}

/// Replace locator 0. The history stays.
fn update_locator(tx: &Transaction<'_>, l: &Locator) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE locator SET key = ?2, symbol = ?3, path = ?4, kind = ?5, name = ?6,
                container = ?7, sig_digest = ?8, body_digest = ?9, body_tokens = ?10,
                input_digest = ?11
         WHERE entity_id = ?1 AND seq = 0",
    )
    .and_then(|mut st| {
        st.execute(params![
            l.entity_id,
            l.key,
            l.symbol,
            l.path,
            l.kind,
            l.name,
            l.container,
            l.sig_digest,
            l.body_digest,
            l.body_tokens,
            l.input_digest
        ])
    })
    .map_err(storage)?;
    Ok(())
}

/// True when the two locators differ in a field that is not `input_digest`.
fn differs(a: &Locator, b: &Locator) -> bool {
    a.key != b.key
        || a.symbol != b.symbol
        || a.path != b.path
        || a.kind != b.kind
        || a.name != b.name
        || a.container != b.container
        || a.sig_digest != b.sig_digest
        || a.body_digest != b.body_digest
        || a.body_tokens != b.body_tokens
}

fn write_outcome(tx: &Transaction<'_>, row: &OutcomeRow) -> Result<(), StoreError> {
    let candidates = if row.candidates.is_empty() {
        None
    } else {
        Some(
            serde_json::to_string(&row.candidates)
                .map_err(|e| StoreError::Serialize(e.to_string()))?,
        )
    };
    tx.prepare_cached(
        "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(entity_id) DO UPDATE SET outcome = excluded.outcome,
           tier = excluded.tier, candidates = excluded.candidates,
           since_digest = excluded.since_digest",
    )
    .and_then(|mut st| {
        st.execute(params![
            row.entity_id,
            row.outcome.as_str(),
            row.tier.map(Tier::as_str),
            candidates,
            row.since_digest
        ])
    })
    .map_err(storage)?;
    Ok(())
}

fn clear_outcome(tx: &Transaction<'_>, entity_id: &str) -> Result<(), StoreError> {
    tx.prepare_cached("DELETE FROM outcome WHERE entity_id = ?1")
        .and_then(|mut st| st.execute([entity_id]))
        .map_err(storage)?;
    Ok(())
}

fn mint(
    tx: &Transaction<'_>,
    ids: &dyn IdSource,
    family: Family,
    item: &Item,
    parent_id: Option<&str>,
    key: &str,
    digest: &str,
) -> Result<String, StoreError> {
    let id = ids.new_id();
    tx.prepare_cached(
        "INSERT INTO entity (id, family, kind, parent_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .and_then(|mut st| {
        st.execute(params![
            id,
            family.as_str(),
            item.kind.as_str(),
            parent_id,
            ids.now()
        ])
    })
    .map_err(storage)?;
    insert_locator(tx, &locator_of(&id, item, key, digest))?;
    Ok(id)
}

/// Apply one bind: update or push the locator, and set the outcome.
fn apply_bind(
    tx: &Transaction<'_>,
    old: &Old,
    item: &Item,
    key: &str,
    tier: Tier,
    digest: &str,
) -> Result<(), StoreError> {
    let new = locator_of(&old.id, item, key, digest);
    let exact = matches!(tier, Tier::T1 | Tier::T1H | Tier::Param);
    let in_place = exact
        && old.cur.path == new.path
        && old.cur.container == new.container
        && old.cur.name == new.name;
    if in_place {
        if differs(&old.cur, &new) {
            update_locator(tx, &new)?;
        }
    } else {
        push_locator_in(tx, &new)?;
    }
    if exact {
        // A `moved` entity stays flagged until accept or reject. Any other state clears.
        if old
            .outcome
            .as_ref()
            .is_some_and(|o| o.outcome != BindOutcome::Moved)
        {
            clear_outcome(tx, &old.id)?;
        }
    } else {
        write_outcome(
            tx,
            &OutcomeRow {
                entity_id: old.id.clone(),
                outcome: BindOutcome::Moved,
                tier: Some(tier),
                candidates: Vec::new(),
                since_digest: digest.into(),
            },
        )?;
    }
    Ok(())
}

/// Rebind the entities of one family to the items of the new run.
pub(super) fn rebind_in(
    tx: &Transaction<'_>,
    input: &Input,
    ids: &dyn IdSource,
    min_tokens: i64,
) -> Result<BindReport, StoreError> {
    let digest = input.input_digest.as_str();
    let olds = load_olds(tx, input.family)?;
    let mut pool = Pool {
        input,
        items: input.items.clone(),
        children: false,
        old_frozen: vec![false; olds.len()],
        new_frozen: vec![false; input.items.len()],
        old_bound: vec![None; olds.len()],
        new_bound: vec![None; input.items.len()],
        hints: vec![None; olds.len()],
        olds,
        vetoes: load_vetoes(tx)?,
        min_tokens,
    };
    match input.family {
        Family::Code => pool.run_code_tiers(),
        Family::Note => pool.run_note_tiers(),
    }
    let mut report = BindReport::default();

    // The entity id of each item. A bound item takes the id of its entity.
    let mut entity_of: Vec<Option<String>> = vec![None; input.items.len()];
    for (n, bound) in pool.new_bound.iter().enumerate() {
        if let Some(o) = bound {
            entity_of[n] = Some(pool.olds[*o].id.clone());
        }
    }
    // Write the binds of the parents.
    for (o, bound) in pool.old_bound.iter().enumerate() {
        let Some((n, tier)) = *bound else { continue };
        let item = pool.item(n);
        apply_bind(tx, &pool.olds[o], item, &item.key, tier, digest)?;
        *report.bound.entry(tier.as_str()).or_default() += 1;
    }
    // Mint an id for each unbound parent item.
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    for (n, item) in input.items.iter().enumerate() {
        if item.is_child() {
            continue;
        }
        by_key.insert(item.key.as_str(), n);
        if entity_of[n].is_none() {
            entity_of[n] = Some(mint(tx, ids, input.family, item, None, &item.key, digest)?);
            report.minted += 1;
        }
    }

    if input.family == Family::Note {
        bind_note_children(
            tx,
            ids,
            &mut pool,
            &mut entity_of,
            &by_key,
            digest,
            &mut report,
        )?;
    }

    // The children bind when the parent has an entity and the name is equal.
    let mut child_old: HashMap<&str, usize> = HashMap::new();
    for (o, old) in pool.olds.iter().enumerate() {
        if old.is_child() {
            child_old.insert(old.cur.key.as_str(), o);
        }
    }
    let mut child_bound: HashSet<usize> = HashSet::new();
    for item in &input.items {
        if input.family != Family::Code {
            break;
        }
        let (Some(parent_key), Some(name)) = (&item.parent_key, &item.child_name) else {
            continue;
        };
        let Some(&parent) = by_key.get(parent_key.as_str()) else {
            continue;
        };
        let Some(parent_id) = entity_of[parent].as_deref() else {
            continue;
        };
        let key = child_key(parent_id, name);
        let found = child_old.get(key.as_str()).copied().filter(|&o| {
            !child_bound.contains(&o)
                && !pool
                    .vetoes
                    .get(&pool.olds[o].id)
                    .is_some_and(|keys| keys.contains(&key))
        });
        match found {
            Some(o) => {
                child_bound.insert(o);
                apply_bind(tx, &pool.olds[o], item, &key, Tier::Param, digest)?;
                *report.bound.entry(Tier::Param.as_str()).or_default() += 1;
            }
            None => {
                mint(tx, ids, input.family, item, Some(parent_id), &key, digest)?;
                report.minted += 1;
            }
        }
    }

    // The old entities that no tier bound.
    let annotated = annotated(tx)?;
    let item_of: HashMap<&str, usize> = pool
        .items
        .iter()
        .enumerate()
        .map(|(n, item)| (item.key.as_str(), n))
        .collect();
    for (o, old) in pool.olds.iter().enumerate() {
        if pool.old_bound[o].is_some() || child_bound.contains(&o) {
            continue;
        }
        let hint = pool.hints[o]
            .as_ref()
            .filter(|_| input.family == Family::Note || !old.is_child());
        let pending = old
            .outcome
            .as_ref()
            .filter(|row| row.outcome == BindOutcome::Ambiguous);
        let mut candidates: BTreeSet<String> = hint
            .iter()
            .flat_map(|(_, found)| found)
            .filter(|&&n| pool.new_bound[n].is_none())
            .map(|&n| pool.items[n].key.clone())
            .collect();
        // A review keeps its candidates. Each of them has a new id since the run that found it, and
        // `accept` can take it until somebody annotates it.
        let vetoes = pool.vetoes.get(&old.id);
        candidates.extend(
            pending
                .iter()
                .flat_map(|row| &row.candidates)
                .filter(|key| {
                    let owner = item_of.get(key.as_str()).map(|&n| pool.new_bound[n]);
                    owner.is_some_and(|o| o.is_none_or(|o| !annotated.contains(&pool.olds[o].id)))
                        && !vetoes.is_some_and(|v| v.contains(*key))
                })
                .cloned(),
        );
        let candidates: Vec<String> = candidates.into_iter().collect();
        let found_by = hint
            .map(|(tier, _)| *tier)
            .or(pending.and_then(|row| row.tier));
        // An `ambiguous` entity that would become `orphaned` keeps a flag with no candidate when
        // it holds that flag already, or when each candidate that still exists is bound to
        // another entity. Else a pending review would vanish.
        let lost_review = old.outcome.as_ref().is_some_and(|row| {
            row.outcome == BindOutcome::Ambiguous && {
                let mut found = row
                    .candidates
                    .iter()
                    .filter_map(|c| item_of.get(c.as_str()));
                row.candidates.is_empty()
                    || found.clone().next().is_some() && found.all(|&n| pool.new_bound[n].is_some())
            }
        });
        let (outcome, tier, candidates) = match candidates.is_empty() {
            false => (BindOutcome::Ambiguous, found_by, candidates),
            _ if lost_review => (BindOutcome::Ambiguous, None, Vec::new()),
            _ => (BindOutcome::Orphaned, None, Vec::new()),
        };
        match outcome {
            BindOutcome::Ambiguous => report.ambiguous += 1,
            _ => report.orphaned += 1,
        }
        let same = old.outcome.as_ref().is_some_and(|row| {
            row.outcome == outcome && row.tier == tier && row.candidates == candidates
        });
        if !same {
            write_outcome(
                tx,
                &OutcomeRow {
                    entity_id: old.id.clone(),
                    outcome,
                    tier,
                    candidates,
                    since_digest: digest.into(),
                },
            )?;
        }
    }

    // The bookkeeping: the bound digest, the recent digests, and the orphan collection.
    let mut recent: Vec<String> = tx
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [META_RECENT_DIGESTS],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(storage)?
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    if recent.last().map(String::as_str) != Some(digest) {
        recent.push(digest.to_owned());
    }
    if recent.len() > ORPHAN_GC_PUBLISHES {
        recent.drain(..recent.len() - ORPHAN_GC_PUBLISHES);
    }
    set_meta(tx, META_RECENT_DIGESTS, &recent.join("\n"))?;
    set_meta(tx, items_meta_key(input.family), &input.items_digest())?;
    orphan_children(tx, input.family, digest)?;
    report.collected = collect_orphans(tx, input.family, &recent)?;
    Ok(report)
}

/// Bind the headings and blocks of the notes, and mint an id for each one that no entity claims.
/// The keys of these children hold the entity id of their note, so the notes are bound first.
fn bind_note_children(
    tx: &Transaction<'_>,
    ids: &dyn IdSource,
    pool: &mut Pool<'_>,
    entity_of: &mut [Option<String>],
    by_key: &HashMap<&str, usize>,
    digest: &str,
    report: &mut BindReport,
) -> Result<(), StoreError> {
    for n in 0..pool.items.len() {
        let item = &pool.items[n];
        let (Some(note_key), Some(suffix)) = (&item.parent_key, &item.child_name) else {
            continue;
        };
        let Some(note) = by_key
            .get(note_key.as_str())
            .and_then(|&p| entity_of[p].clone())
        else {
            continue;
        };
        let key = child_key(&note, suffix);
        let item = &mut pool.items[n];
        item.key = key;
        item.parent_key = Some(note);
    }
    pool.children = true;
    pool.run_child_tiers();
    for (o, bound) in pool.old_bound.clone().into_iter().enumerate() {
        let Some((n, tier)) = bound else { continue };
        let old = &pool.olds[o];
        if !old.is_child() {
            continue;
        }
        let item = &pool.items[n];
        apply_bind(tx, old, item, &item.key, tier, digest)?;
        // A block that moved to another note has a new parent.
        if old.parent_id != item.parent_key {
            tx.execute(
                "UPDATE entity SET parent_id = ?2 WHERE id = ?1",
                params![old.id, item.parent_key],
            )
            .map_err(storage)?;
        }
        entity_of[n] = Some(old.id.clone());
        *report.bound.entry(tier.as_str()).or_default() += 1;
    }
    for n in 0..pool.items.len() {
        let item = &pool.items[n];
        if !item.is_child() || item.key.is_empty() || pool.new_bound[n].is_some() {
            continue;
        }
        let parent = item.parent_key.clone();
        mint(
            tx,
            ids,
            Family::Note,
            item,
            parent.as_deref(),
            &item.key,
            digest,
        )?;
        report.minted += 1;
    }
    Ok(())
}

/// Read one `meta` value.
pub(super) fn meta(tx: &Transaction<'_>, key: &str) -> Result<Option<String>, StoreError> {
    tx.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .map_err(storage)
}

pub(super) fn set_meta(tx: &Transaction<'_>, key: &str, value: &str) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(storage)?;
    Ok(())
}

/// Delete each orphan whose state is older than the recent digests. An entity with an annotation stays,
/// and the parent of one too: the key of a child holds the id of its parent.
fn collect_orphans(
    tx: &Transaction<'_>,
    family: Family,
    recent: &[String],
) -> Result<usize, StoreError> {
    let recent: HashSet<&str> = recent.iter().map(String::as_str).collect();
    let dead: Vec<String> = {
        let mut st = tx
            .prepare(
                "SELECT o.entity_id, o.since_digest FROM outcome o
                 JOIN entity e ON e.id = o.entity_id
                 WHERE e.family = ?1 AND o.outcome = 'orphaned'
                   AND NOT EXISTS (SELECT 1 FROM annotation a WHERE a.entity_id = o.entity_id)
                   AND NOT EXISTS (SELECT 1 FROM entity c JOIN annotation a ON a.entity_id = c.id
                                   WHERE c.parent_id = o.entity_id)",
            )
            .map_err(storage)?;
        let rows = st
            .query_map([family.as_str()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(storage)?;
        let mut dead = Vec::new();
        for row in rows {
            let (id, since) = row.map_err(storage)?;
            if !recent.contains(since.as_str()) {
                dead.push(id);
            }
        }
        dead
    };
    for id in &dead {
        for sql in [
            "DELETE FROM locator WHERE entity_id = ?1",
            "DELETE FROM outcome WHERE entity_id = ?1",
            "DELETE FROM veto WHERE entity_id = ?1",
            "DELETE FROM entity WHERE id = ?1",
        ] {
            tx.prepare_cached(sql)
                .and_then(|mut st| st.execute([id]))
                .map_err(storage)?;
        }
    }
    Ok(dead.len())
}

/// Orphan each child whose parent is orphaned. A parent that `reject` orphaned leaves its
/// parameters `matched` in the store, and no rebinding runs when the input stays the same.
pub(super) fn orphan_children(
    tx: &Transaction<'_>,
    family: Family,
    digest: &str,
) -> Result<usize, StoreError> {
    tx.execute(
        "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
         SELECT c.id, 'orphaned', NULL, NULL, ?1 FROM entity c
         JOIN outcome p ON p.entity_id = c.parent_id AND p.outcome = 'orphaned'
         WHERE c.family = ?2
           AND NOT EXISTS (SELECT 1 FROM outcome o WHERE o.entity_id = c.id AND o.outcome = 'orphaned')
         ON CONFLICT(entity_id) DO UPDATE SET outcome = 'orphaned', tier = NULL,
           candidates = NULL, since_digest = excluded.since_digest",
        params![digest, family.as_str()],
    )
    .map_err(storage)
}
