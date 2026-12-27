//! Order in the text: in a scope whose code runs in the order of the text, a name is bound from
//! its first binding on.
//!
//! Code that runs later, such as the body of a function, sees every binding. A loop makes the
//! bindings in it visible from all of it, because the next round runs them before the code above.
//!
//! The one rule about control flow is for a statement that runs exactly one of its branches, such
//! as an `if` with an `else`, or a statement that always binds a name anew. When every branch binds
//! a name, the earlier bindings of the name are gone for the code that follows the statement in the
//! same block. A parameter and a binding with a written type stay: they describe the name in all
//! of the scope.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use scippy_model::DeclKind;

use crate::assemble::Branch;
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

/// The code that no longer sees the bindings before a statement.
#[derive(Clone, Copy)]
struct Hidden {
    /// The start of the statement.
    from: u32,
    code: Span,
    /// The code is all that follows the statement in the scope.
    whole_scope: bool,
}

/// Hide each binding from the code that follows a statement which binds its name anew on every
/// path. `rebinds` holds the declarations that always do. `maybe` holds the code that can bind
/// nothing, the branches among it: a binding that lies in such code within a branch does not count.
pub(crate) fn hide_replaced(
    scopes: &Scopes,
    defs: &mut [Def],
    branches: &[Branch],
    rebinds: &[Span],
    maybe: &[Span],
) {
    let mut statements: BTreeMap<(u32, Span), (Vec<Span>, bool)> = BTreeMap::new();
    for branch in branches {
        let statement = statements
            .entry((branch.statement.len(), branch.statement))
            .or_default();
        statement.0.push(branch.span);
        statement.1 |= branch.default;
    }
    let maybe = Nest::new(maybe);
    // What a statement in the block hides in a scope.
    let hidden = |scope: ScopeId, statement: Span, block: Option<Span>| {
        let visible = scopes.get(scope).visible();
        let inner = block.filter(|b| visible.contains(*b) && *b != visible);
        Hidden {
            from: statement.start,
            code: Span {
                start: statement.end,
                end: inner.map_or(visible.end, |b| b.end),
            },
            whole_scope: inner.is_none(),
        }
    };
    let rebinds: HashSet<Span> = rebinds.iter().copied().collect();
    let mut replaced: HashMap<(ScopeId, String), Vec<Hidden>> = HashMap::new();
    // The names that the code of each block surely binds.
    let mut bound: HashMap<Option<Span>, HashSet<(ScopeId, String)>> = HashMap::new();
    for def in defs.iter() {
        if let Reach::Lexical {
            explicit: false, ..
        } = def.reach
        {
            let name = (def.scope, def.name.clone());
            let block = maybe.innermost(def.name_span);
            if rebinds.contains(&def.extent) {
                let all = replaced.entry(name.clone()).or_default();
                all.push(hidden(def.scope, def.extent, block));
            }
            bound.entry(block).or_default().insert(name);
        }
    }
    // Inner statements come first, so an outer one knows what they bind.
    for ((_, whole), (branches, default)) in statements {
        if !default {
            continue;
        }
        let scope = scopes.at(whole.start);
        let mut names = bound.get(&Some(branches[0])).cloned().unwrap_or_default();
        names.retain(|name| {
            name.0 == scope
                && branches[1..]
                    .iter()
                    .all(|b| bound.get(&Some(*b)).is_some_and(|n| n.contains(name)))
        });
        let block = maybe.innermost(whole);
        let after = hidden(scope, whole, block);
        for name in &names {
            replaced.entry(name.clone()).or_default().push(after);
        }
        bound.entry(block).or_default().extend(names);
    }
    for all in replaced.values_mut() {
        all.sort_by_key(|h| h.from);
    }
    for def in defs.iter_mut() {
        let Some(all) = replaced.get(&(def.scope, def.name.clone())) else {
            continue;
        };
        // A parameter and a written type speak for the name in all of the scope. A member of a
        // type is no binding of its scope.
        if def.member_of.is_some()
            || def.kind() == Some(DeclKind::Parameter)
            || def.written().is_some_and(|w| w.ty.is_some())
        {
            continue;
        }
        let after = all.partition_point(|h| h.from <= def.name_span.start);
        for hidden in &all[after..] {
            def.hidden.push(hidden.code);
            // The code of every later statement lies in this one.
            if hidden.whole_scope {
                def.replaced = true;
                break;
            }
        }
    }
}

/// Spans of a syntax tree: two of them nest or lie apart.
struct Nest {
    /// Sorted by start, the longer first, each with the place of the one around it.
    spans: Vec<(Span, Option<usize>)>,
}

impl Nest {
    fn new(spans: &[Span]) -> Self {
        let mut sorted = spans.to_vec();
        sorted.sort_by_key(|s| (s.start, Reverse(s.end)));
        sorted.dedup();
        let mut open: Vec<usize> = Vec::new();
        let mut spans: Vec<(Span, Option<usize>)> = Vec::with_capacity(sorted.len());
        for (i, span) in sorted.into_iter().enumerate() {
            while open.last().is_some_and(|&t| !spans[t].0.contains(span)) {
                open.pop();
            }
            spans.push((span, open.last().copied()));
            open.push(i);
        }
        Self { spans }
    }

    /// The smallest span that holds `inner`.
    fn innermost(&self, inner: Span) -> Option<Span> {
        let after = self.spans.partition_point(|s| s.0.start <= inner.start);
        let mut at = after.checked_sub(1);
        while let Some(i) = at {
            let (span, parent) = self.spans[i];
            if span.contains(inner) {
                return Some(span);
            }
            at = parent;
        }
        None
    }
}
