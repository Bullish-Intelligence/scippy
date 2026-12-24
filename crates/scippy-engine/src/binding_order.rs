//! Order in the text: in a scope whose code runs in the order of the text, a name is bound from
//! its first binding on.
//!
//! The rule goes no further than the text. It follows no control flow. Code that runs later, such
//! as the body of a function, sees every binding. A loop makes the bindings in it visible from
//! all of it, because the next round runs them before the code above.

use std::collections::HashMap;

use crate::facts::{Def, Reach, ScopeId, Scopes};
use crate::span::{Span, containing, disjoint};

/// Set where each name of a scope in order becomes visible, and the loop that repeats it.
pub(crate) fn order_bindings(scopes: &Scopes, defs: &mut [Def], loops: &[Span]) {
    let loops = disjoint(loops);
    let mut first: HashMap<(ScopeId, &str), u32> = HashMap::new();
    for def in defs.iter() {
        if let Reach::Lexical {
            explicit: false, ..
        } = def.reach
            && scopes.get(def.scope).in_order
        {
            let at = first
                .entry((def.scope, def.name.as_str()))
                .or_insert(def.name_span.start);
            *at = (*at).min(def.name_span.start);
        }
    }
    let starts: Vec<Option<u32>> = defs
        .iter()
        .map(|d| first.get(&(d.scope, d.name.as_str())).copied())
        .collect();
    for (def, start) in defs.iter_mut().zip(starts) {
        let (
            Some(start),
            Reach::Lexical {
                explicit: false,
                visible,
                from,
                repeat,
            },
        ) = (start, &mut def.reach)
        else {
            continue;
        };
        *from = start;
        *repeat = containing(&loops, def.name_span).filter(|l| visible.contains(*l));
    }
}
