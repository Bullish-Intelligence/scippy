//! The one JSON projection of a stored reference.
//!
//! `export` and `explain` both call [`reference_value`]. The fields that describe the outcome
//! come from this one place: `kind`, `outcome`, `reason`, `limited`, `candidates`, `ambiguity`,
//! and `unordered`. A caller
//! adds the fields that depend on its own place, such as `file`, `span`, and `target`.

use scippy_metalayer::{ReferenceRecord, StoredOutcome, SymbolRef};
use serde_json::{Map, Value, json};

/// Turn a stored reference into its JSON fields.
///
/// - `outcome` is `resolved`, `ambiguous`, `unresolved`, `bounded`, or `unknown`.
/// - `reason` is set for `unresolved` and `bounded` only.
/// - `limited` is the stable name of the bound that stopped the search of a resolved reference.
///   It is `null` when the search had no limit.
/// - `ambiguity` is `competing` or `union` for an `ambiguous` reference, and `null` otherwise.
/// - `unordered` is `true` when an `ambiguous` reference needs the order of a class that has none,
///   and `false` for any other `ambiguous` reference. It is `null` for every other outcome.
/// - `candidates` holds the symbols of an `ambiguous` reference, sorted and without duplicates.
///   `candidate` turns one symbol into its JSON value, because each command shows a symbol in
///   its own form.
pub(super) fn reference_value(
    reference: &ReferenceRecord,
    candidate: fn(&SymbolRef) -> Value,
) -> Map<String, Value> {
    let (outcome, reason, limited, ambiguity, unordered, candidates) = match &reference.outcome {
        StoredOutcome::Resolved { limit, .. } => ("resolved", None, *limit, None, None, Vec::new()),
        StoredOutcome::Ambiguous {
            candidates,
            kind,
            unordered,
        } => {
            let mut sorted = candidates.to_vec();
            sorted.sort();
            sorted.dedup();
            (
                "ambiguous",
                None,
                None,
                Some(kind.code()),
                Some(*unordered),
                sorted,
            )
        }
        StoredOutcome::Unresolved { reason } => (
            "unresolved",
            Some(reason.as_str()),
            None,
            None,
            None,
            Vec::new(),
        ),
        StoredOutcome::Bounded { bound } => {
            ("bounded", Some(bound.code()), None, None, None, Vec::new())
        }
        _ => ("unknown", None, None, None, None, Vec::new()),
    };
    let Value::Object(map) = json!({
        "kind": reference.kind.map(|k| k.code()),
        "outcome": outcome,
        "reason": reason,
        "limited": limited.map(|b| b.code()),
        "ambiguity": ambiguity,
        "unordered": unordered,
        "candidates": candidates.iter().map(candidate).collect::<Vec<_>>(),
    }) else {
        unreachable!("json! of an object is an object")
    };
    map
}
