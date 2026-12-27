//! The one JSON projection of a reference.
//!
//! `export` and `explain` both call [`reference_value`]. The fields that describe the outcome
//! come from this one place: `kind`, `outcome`, `reason`, `candidates`, `ambiguity`, and
//! `unordered`. A caller adds the fields that depend on its own place, such as `file`, `span`, and
//! `target`.

use scippy::model::{Outcome, Reference, ReferenceKind};
use scippy::store::{Facts, Symbol};
use serde_json::{Map, Value, json};

/// Turn a reference into its JSON fields.
///
/// - `outcome` is `resolved`, `ambiguous`, or `unresolved`.
/// - `reason` is set for `unresolved` only.
/// - `ambiguity` is `competing` or `union` for an `ambiguous` reference, and `null` otherwise.
/// - `unordered` is `true` when an `ambiguous` reference needs the order of a class that has none,
///   and `false` for any other `ambiguous` reference. It is `null` for every other outcome.
/// - `candidates` holds the symbols of an `ambiguous` reference, sorted and without duplicates.
///   `candidate` turns one symbol into its JSON value, because each command shows a symbol in
///   its own form.
pub(super) fn reference_value(
    facts: &Facts,
    reference: &Reference,
    candidate: fn(Symbol<'_>) -> Value,
) -> Map<String, Value> {
    let (mut reason, mut ambiguity, mut order) = (None, None, None);
    let mut symbols = Vec::new();
    match &reference.outcome {
        Outcome::Resolved { .. } => {}
        Outcome::Ambiguous {
            candidates,
            kind,
            unordered,
        } => {
            symbols.extend(candidates.iter().map(|target| facts.symbol(*target)));
            symbols.sort();
            symbols.dedup();
            ambiguity = Some(kind.code());
            order = Some(*unordered);
        }
        Outcome::Unresolved { reason: text } => reason = Some(text.as_str()),
    }
    let Value::Object(map) = json!({
        "kind": reference.kind.map(ReferenceKind::code),
        "outcome": reference.outcome.code(),
        "reason": reason,
        "ambiguity": ambiguity,
        "unordered": order,
        "candidates": symbols.into_iter().map(candidate).collect::<Vec<_>>(),
    }) else {
        unreachable!("json! of an object is an object")
    };
    map
}
