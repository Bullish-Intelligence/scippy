//! The one JSON projection of a stored reference.
//!
//! `export` and `explain` both call [`reference_value`]. The fields that describe the outcome
//! come from this one place: `kind`, `outcome`, `reason`, `limited`, and `candidates`. A caller
//! adds the fields that depend on its own place, such as `file`, `span`, and `target`.

use scippy_metalayer::{ReferenceRecord, StoredOutcome, SymbolRef};
use serde_json::{Map, Value, json};

/// Turn a stored reference into its JSON fields.
///
/// - `outcome` is `resolved`, `ambiguous`, `unresolved`, `bounded`, or `unknown`.
/// - `reason` is set for `unresolved` and `bounded` only.
/// - `limited` is the stable name of the bound that stopped the search of a resolved reference.
///   It is `null` when the search had no limit.
/// - `candidates` holds the symbols of an `ambiguous` reference, sorted and without duplicates.
///   `candidate` turns one symbol into its JSON value, because each command shows a symbol in
///   its own form.
pub(super) fn reference_value(
    reference: &ReferenceRecord,
    candidate: fn(&SymbolRef) -> Value,
) -> Map<String, Value> {
    let (outcome, reason, candidates) = match &reference.outcome {
        StoredOutcome::Resolved(_) => ("resolved", None, Vec::new()),
        StoredOutcome::Ambiguous(candidates) => {
            let mut sorted = candidates.clone();
            sorted.sort();
            sorted.dedup();
            ("ambiguous", None, sorted)
        }
        StoredOutcome::Unresolved(reason) => ("unresolved", Some(reason.clone()), Vec::new()),
        StoredOutcome::Bounded(bound) => ("bounded", Some(bound.clone()), Vec::new()),
        _ => ("unknown", None, Vec::new()),
    };
    let Value::Object(map) = json!({
        "kind": reference.kind.map(|k| k.code()),
        "outcome": outcome,
        "reason": reason,
        "limited": reference.limited.map(|b| b.code()),
        "candidates": candidates.iter().map(candidate).collect::<Vec<_>>(),
    }) else {
        unreachable!("json! of an object is an object")
    };
    map
}
