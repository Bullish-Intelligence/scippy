//! Bind the canonical snapshot to durable identity ids.
//!
//! Code entities match by their stable key, then by their declaration facts and position. Notes
//! match by their stable key (which carries an explicit external id) or by path. A move or a
//! rename keeps the durable id and its annotations. When two candidates are equally good, a new
//! entity records both candidates as ambiguous, and the annotated candidates stay available for
//! review.

use std::collections::{BTreeSet, HashMap};

use rusqlite::{OptionalExtension, params};
use scippy_model::{BaseKind, Snapshot};

use super::*;

/// What one canonical binding pass did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BindSummary {
    pub bound: usize,
    pub minted: usize,
    pub moved: usize,
    pub ambiguous: usize,
    pub orphaned: usize,
    pub matched: usize,
}

fn entity_kind(kind: &scippy_model::Kind) -> EntityKind {
    match kind.base {
        BaseKind::Module => EntityKind::Module,
        BaseKind::Class | BaseKind::Type => EntityKind::Class,
        BaseKind::Function => EntityKind::Function,
        BaseKind::Method => EntityKind::Method,
        BaseKind::Variable | BaseKind::Field | BaseKind::Alias | BaseKind::Other => {
            EntityKind::Variable
        }
        BaseKind::Parameter => EntityKind::Parameter,
        BaseKind::Note => EntityKind::Note,
        BaseKind::Section => EntityKind::Heading,
        BaseKind::Anchor | BaseKind::Block => EntityKind::Block,
    }
}

fn family(family: &scippy_model::Code) -> Family {
    if family.as_str() == "notes" || family.as_str() == "note" {
        Family::Note
    } else {
        Family::Code
    }
}

fn key_text(entity: &scippy_model::Entity) -> String {
    serde_json::to_string(&entity.key).unwrap_or_else(|_| entity.name.clone())
}

struct Desired {
    snapshot_ix: usize,
    key: String,
    family: Family,
    kind: EntityKind,
    name: String,
    path: String,
    container: String,
    sig: Option<String>,
    body: Option<String>,
    body_tokens: Option<i64>,
    external: Option<String>,
}

struct Existing {
    id: String,
    fresh: bool,
    family: Family,
    kind: EntityKind,
    key: String,
    name: String,
    path: String,
    container: String,
    sig: Option<String>,
    body: Option<String>,
}

impl IdentityStore {
    /// Bind the declarations of `snapshot` to durable entity ids. `input_digest` identifies the
    /// facts input; an equal digest skips the pass.
    pub fn bind_snapshot(
        &mut self,
        snapshot: &Snapshot,
        ids: &dyn IdSource,
        input_digest: &str,
    ) -> Result<BindSummary, ScippyError> {
        if self.meta(META_BOUND_INPUT_DIGEST)?.as_deref() == Some(input_digest) {
            return Ok(BindSummary::default());
        }
        let mut desired = Vec::new();
        for file in &snapshot.files {
            for site in &file.sites {
                let ix = site.entity.0 as usize;
                let Some(entity) = snapshot.entities.get(ix) else {
                    continue;
                };
                if desired.iter().any(|d: &Desired| d.snapshot_ix == ix) {
                    continue;
                }
                let parents: Vec<String> =
                    entity.key.parents.iter().map(|p| p.name.clone()).collect();
                let external = entity
                    .key
                    .own
                    .discriminator
                    .clone()
                    .or_else(|| entity.key.origin.package.as_ref().map(|_| String::new()))
                    .filter(|s| !s.is_empty());
                desired.push(Desired {
                    snapshot_ix: ix,
                    key: key_text(entity),
                    family: family(&entity.family),
                    kind: entity_kind(&entity.kind),
                    name: entity.name.clone(),
                    path: file.path.as_str().to_owned(),
                    container: join_container(&parents),
                    sig: entity.digests.as_ref().map(|d| d.signature.clone()),
                    body: entity.digests.as_ref().map(|d| d.body.clone()),
                    body_tokens: entity.digests.as_ref().map(|d| i64::from(d.body_tokens)),
                    external,
                });
            }
        }
        // Entities with no site in the snapshot have no locator to bind.
        let mut existing: Vec<Existing> = Vec::new();
        {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT e.id, e.family, e.kind, l.key, l.name, l.path, l.container,
                            l.sig_digest, l.body_digest
                     FROM entity e JOIN locator l ON l.entity_id = e.id AND l.seq = 0",
                )
                .map_err(storage)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<String>>(8)?,
                    ))
                })
                .map_err(storage)?;
            for row in rows {
                let (id, fam, kind, key, name, path, container, sig, body) =
                    row.map_err(storage)?;
                existing.push(Existing {
                    fresh: true,
                    id,
                    family: Family::parse(&fam).unwrap_or(Family::Code),
                    kind: EntityKind::parse(&kind).unwrap_or(EntityKind::Variable),
                    key,
                    name,
                    path,
                    container,
                    sig,
                    body,
                });
            }
        }
        let mut claimed: BTreeSet<String> = BTreeSet::new();
        let mut id_of: HashMap<usize, String> = HashMap::new();
        let mut summary = BindSummary::default();
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;

        for item in &desired {
            // 1. Exact stable key.
            let exact: Vec<&Existing> = existing
                .iter()
                .filter(|e| {
                    !claimed.contains(&e.id) && e.family == item.family && e.key == item.key
                })
                .collect();
            let mut candidates: Vec<&Existing> = if exact.len() == 1 {
                exact
            } else {
                // 2. Locator facts.
                existing
                    .iter()
                    .filter(|e| {
                        !claimed.contains(&e.id)
                            && e.family == item.family
                            && e.kind == item.kind
                            && e.container == item.container
                            && if item.family == Family::Code {
                                (e.name == item.name && e.path == item.path)
                                    || (item.body.is_some() && e.body == item.body)
                                    || (item.sig.is_some() && e.sig == item.sig)
                            } else {
                                e.path == item.path
                                    || (item.external.is_some()
                                        && e.key.contains(item.external.as_deref().unwrap_or("")))
                            }
                    })
                    .collect()
            };
            // Prefer exact path+name when there are several.
            if candidates.len() > 1 {
                let strong: Vec<&Existing> = candidates
                    .iter()
                    .copied()
                    .filter(|e| e.path == item.path && e.name == item.name)
                    .collect();
                if !strong.is_empty() {
                    candidates = strong;
                }
            }
            if candidates.len() == 1 {
                let found = candidates[0];
                claimed.insert(found.id.clone());
                id_of.insert(item.snapshot_ix, found.id.clone());
                summary.bound += 1;
                let moved =
                    found.key != item.key || found.path != item.path || found.name != item.name;
                let locator = Locator {
                    entity_id: found.id.clone(),
                    seq: 0,
                    key: item.key.clone(),
                    symbol: None,
                    path: item.path.clone(),
                    kind: item.kind.as_str().to_owned(),
                    name: item.name.clone(),
                    container: item.container.clone(),
                    sig_digest: item.sig.clone(),
                    body_digest: item.body.clone(),
                    body_tokens: item.body_tokens,
                    input_digest: input_digest.to_owned(),
                };
                push_locator_in(&tx, &locator)?;
                if moved {
                    summary.moved += 1;
                    let tier = if item.family == Family::Note {
                        Tier::M2
                    } else if found.key == item.key {
                        Tier::T2
                    } else {
                        Tier::T3
                    };
                    tx.execute(
                        "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
                         VALUES (?1, 'moved', ?2, NULL, ?3)
                         ON CONFLICT(entity_id) DO UPDATE SET outcome='moved', tier=excluded.tier,
                           candidates=NULL, since_digest=excluded.since_digest",
                        params![found.id, tier.as_str(), input_digest],
                    )
                    .map_err(storage)?;
                } else {
                    tx.execute("DELETE FROM outcome WHERE entity_id = ?1", [&found.id])
                        .map_err(storage)?;
                    summary.matched += 1;
                }
            } else if candidates.len() > 1 {
                // Equally good candidates: mint a review entity with the candidates, keeping
                // every existing entity and its annotations.
                let id = ids.new_id();
                tx.execute(
                    "INSERT INTO entity (id, family, kind, parent_id, created_at)
                     VALUES (?1, ?2, ?3, NULL, ?4)",
                    params![id, item.family.as_str(), item.kind.as_str(), ids.now()],
                )
                .map_err(storage)?;
                let locator = Locator {
                    entity_id: id.clone(),
                    seq: 0,
                    key: item.key.clone(),
                    symbol: None,
                    path: item.path.clone(),
                    kind: item.kind.as_str().to_owned(),
                    name: item.name.clone(),
                    container: item.container.clone(),
                    sig_digest: item.sig.clone(),
                    body_digest: item.body.clone(),
                    body_tokens: item.body_tokens,
                    input_digest: input_digest.to_owned(),
                };
                push_locator_in(&tx, &locator)?;
                let keys: Vec<String> = candidates.iter().map(|e| e.key.clone()).collect();
                let candidates_json =
                    serde_json::to_string(&keys).unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
                     VALUES (?1, 'ambiguous', NULL, ?2, ?3)",
                    params![id, candidates_json, input_digest],
                )
                .map_err(storage)?;
                id_of.insert(item.snapshot_ix, id);
                summary.minted += 1;
                summary.ambiguous += 1;
            } else {
                let id = ids.new_id();
                tx.execute(
                    "INSERT INTO entity (id, family, kind, parent_id, created_at)
                     VALUES (?1, ?2, ?3, NULL, ?4)",
                    params![id, item.family.as_str(), item.kind.as_str(), ids.now()],
                )
                .map_err(storage)?;
                let locator = Locator {
                    entity_id: id.clone(),
                    seq: 0,
                    key: item.key.clone(),
                    symbol: None,
                    path: item.path.clone(),
                    kind: item.kind.as_str().to_owned(),
                    name: item.name.clone(),
                    container: item.container.clone(),
                    sig_digest: item.sig.clone(),
                    body_digest: item.body.clone(),
                    body_tokens: item.body_tokens,
                    input_digest: input_digest.to_owned(),
                };
                push_locator_in(&tx, &locator)?;
                id_of.insert(item.snapshot_ix, id);
                summary.minted += 1;
            }
        }
        // Parent links between durable ids.
        for item in &desired {
            if let Some(entity) = snapshot.entities.get(item.snapshot_ix)
                && let Some(parent_ix) = entity.container
                && let Some(parent_id) = id_of.get(&(parent_ix.0 as usize))
                && let Some(child_id) = id_of.get(&item.snapshot_ix)
            {
                tx.execute(
                    "UPDATE entity SET parent_id = ?1 WHERE id = ?2",
                    params![parent_id, child_id],
                )
                .map_err(storage)?;
            }
        }
        // Old entities that are no longer in the snapshot are orphaned and keep annotations.
        for old in existing
            .iter_mut()
            .filter(|e| e.fresh && !claimed.contains(&e.id))
        {
            let existing_outcome: Option<String> = tx
                .query_row(
                    "SELECT outcome FROM outcome WHERE entity_id = ?1",
                    [&old.id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)?;
            if existing_outcome.as_deref() != Some("orphaned") {
                tx.execute(
                    "INSERT INTO outcome (entity_id, outcome, tier, candidates, since_digest)
                     VALUES (?1, 'orphaned', NULL, NULL, ?2)
                     ON CONFLICT(entity_id) DO UPDATE SET
                       outcome = CASE WHEN outcome = 'ambiguous' THEN 'ambiguous' ELSE 'orphaned' END,
                       tier = NULL, since_digest = excluded.since_digest",
                    params![old.id, input_digest],
                )
                .map_err(storage)?;
                summary.orphaned += 1;
            }
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![META_BOUND_INPUT_DIGEST, input_digest],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(summary)
    }
}
