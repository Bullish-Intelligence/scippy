//! The list of names that a module exports.
//!
//! A pack marks the assignments to the list. The list counts when every assignment to it writes
//! the names out as a sequence of strings. The names of all assignments join. A list that is
//! built in another way is not read, and the module has the rule of its language for the names
//! that a star import brings.

use std::collections::{BTreeMap, BTreeSet};

use crate::assemble::ExportDraft;
use crate::span::Span;

/// What the drafts say about one assignment.
#[derive(Default)]
struct Source {
    sequence: bool,
    elements: BTreeSet<Span>,
    strings: BTreeMap<Span, Span>,
}

/// The exported names, or `None` when the module has no list or builds it in another way.
pub(crate) fn export_list(text: &str, drafts: &[ExportDraft]) -> Option<Vec<String>> {
    let mut sources: BTreeMap<Span, Source> = BTreeMap::new();
    for draft in drafts {
        let source = sources.entry(draft.source).or_default();
        source.sequence |= draft.sequence;
        source.elements.extend(draft.element);
        if let (Some(element), Some(item)) = (draft.element, draft.item) {
            source.strings.insert(element, item);
        }
    }
    let mut names = BTreeSet::new();
    for source in sources.values() {
        let written_out = source.sequence
            && source
                .elements
                .iter()
                .all(|e| source.strings.contains_key(e));
        if !written_out {
            return None;
        }
        names.extend(
            source
                .strings
                .values()
                .map(|item| text[item.start as usize..item.end as usize].to_owned()),
        );
    }
    (!sources.is_empty()).then(|| names.into_iter().collect())
}
