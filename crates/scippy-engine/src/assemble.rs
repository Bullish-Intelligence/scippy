//! Drafts to facts: the one place that makes the scopes, the declarations, and the ids of a file.
//!
//! The extractor reports what each match said. This module merges the reports of one name,
//! places each name in a scope, and drops what the code cancels.

use std::collections::{BTreeMap, HashMap, HashSet};

use scippy_model::DeclKind;

use crate::facts::{
    Binding, Decl, Def, Expr, FileFacts, Glob, Import, Index, LocalDef, Narrow, Reach, Ref,
    RefIndex, RefKind, Scope, ScopeId, Scopes, Written,
};
use crate::span::Span;
use crate::syntax::Tree;

/// What the matches of the queries said about one file.
#[derive(Default)]
pub(crate) struct Drafts {
    pub scopes: Vec<ScopeDraft>,
    pub defs: Vec<DefDraft>,
    pub imports: Vec<ImportDraft>,
    /// One reference for each span, the most specific one.
    pub refs: Vec<Ref>,
    /// Names inside these spans are not references.
    pub ignore: Vec<Span>,
    /// A declaration of the name at this span, in its scope, binds no new name.
    pub unbind: Vec<Span>,
    /// Names at these spans declare nothing.
    pub undeclared: Vec<Span>,
    pub exprs: BTreeMap<Span, Expr>,
    pub narrows: Vec<Narrow>,
    pub globs: Vec<Glob>,
}

pub(crate) struct ScopeDraft {
    pub span: Span,
    pub inner: Option<Span>,
    pub hide_from_children: bool,
    pub members: bool,
}

pub(crate) struct DefDraft {
    pub kind: DeclKind,
    pub name_span: Span,
    pub extent: Span,
    pub body: Option<Span>,
    pub visible: Option<Span>,
    pub owner: bool,
    pub hidden_in_head: bool,
    pub written: Written,
}

pub(crate) struct ImportDraft {
    pub name_span: Span,
    pub whole: Span,
    pub module: String,
    pub item: Option<Span>,
}

/// Make the facts of a file of `text`.
pub(crate) fn assemble(text: &str, drafts: Drafts, tree: &Tree) -> FileFacts {
    let scopes = scopes_of(drafts.scopes, text.len());
    let mut defs = declared(
        &scopes,
        text,
        merged(declarations(drafts.defs, &drafts.undeclared)),
    );
    defs.extend(drafts.imports.iter().map(|i| imported(&scopes, text, i)));
    defs.sort_by_key(|d| (d.name_span, d.kind().map(|k| k.code())));
    for at in &drafts.unbind {
        let (name, here) = (
            &text[at.start as usize..at.end as usize],
            scopes.at(at.start),
        );
        defs.retain(|d| {
            !(d.name == name && d.scope == here && d.kind() != Some(DeclKind::Parameter))
        });
    }
    let refs = references(drafts.refs, &drafts.ignore, &defs, &drafts.imports);
    let index = index_of(&scopes, &defs, &refs);
    FileFacts {
        scopes,
        defs,
        refs,
        globs: drafts.globs,
        exprs: drafts.exprs,
        narrows: drafts.narrows,
        syntax_error: tree.has_error(),
        index,
    }
}

/// The scopes, the whole file first, each with its parent.
fn scopes_of(mut drafts: Vec<ScopeDraft>, len: usize) -> Scopes {
    drafts.push(ScopeDraft {
        span: Span::new(0, len),
        inner: None,
        hide_from_children: false,
        members: false,
    });
    drafts.sort_by_key(|s| (s.span.start, std::cmp::Reverse(s.span.end)));
    drafts.dedup_by(|b, a| {
        let same = a.span == b.span;
        if same {
            a.inner = a.inner.or(b.inner);
            a.hide_from_children |= b.hide_from_children;
            a.members |= b.members;
        }
        same
    });
    let mut open: Vec<usize> = Vec::new();
    let mut scopes: Vec<Scope> = Vec::with_capacity(drafts.len());
    for (i, d) in drafts.iter().enumerate() {
        while open
            .last()
            .is_some_and(|&t| !scopes[t].span.contains(d.span))
        {
            open.pop();
        }
        scopes.push(Scope {
            span: d.span,
            inner: d.inner,
            parent: open.last().map(|&t| ScopeId(t as u32)),
            hide_from_children: d.hide_from_children,
            members: d.members,
        });
        open.push(i);
    }
    Scopes(scopes)
}

/// The drafts of the names that declare something.
fn declarations(drafts: Vec<DefDraft>, undeclared: &[Span]) -> Vec<DefDraft> {
    let undeclared: HashSet<Span> = undeclared.iter().copied().collect();
    drafts
        .into_iter()
        .filter(|d| !undeclared.contains(&d.name_span))
        .collect()
}

/// One draft for each name and kind. Each query adds the facts that it knows.
fn merged(drafts: Vec<DefDraft>) -> Vec<DefDraft> {
    let mut by_key: HashMap<(Span, DeclKind), DefDraft> = HashMap::new();
    for d in drafts {
        match by_key.entry((d.name_span, d.kind)) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(d);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => merge(slot.get_mut(), d),
        }
    }
    by_key.into_values().collect()
}

fn merge(into: &mut DefDraft, other: DefDraft) {
    into.body = into.body.or(other.body);
    into.visible = into.visible.or(other.visible);
    into.owner |= other.owner;
    into.hidden_in_head |= other.hidden_in_head;
    let (a, b) = (&mut into.written, other.written);
    a.ty = a.ty.or(b.ty);
    a.iter = a.iter.or(b.iter);
    a.enter = a.enter.or(b.enter);
    a.returns = a.returns.or(b.returns);
    a.receiver = a.receiver.or(b.receiver);
    a.packing = a.packing.or(b.packing);
    a.element = a.element.or(b.element);
    a.is_async |= b.is_async;
    a.property |= b.property;
    for (mine, theirs) in [(&mut a.values, b.values), (&mut a.bases, b.bases)] {
        mine.extend(theirs);
        mine.sort();
        mine.dedup();
    }
}

fn declared(scopes: &Scopes, text: &str, drafts: Vec<DefDraft>) -> Vec<Def> {
    drafts
        .into_iter()
        .map(|d| {
            let scope = if d.owner {
                scopes.enclosing_members(d.extent)
            } else {
                scopes.enclosing(d.extent)
            };
            let reach = if d.owner {
                Reach::Member
            } else {
                Reach::Lexical {
                    visible: d.visible.unwrap_or(scopes.get(scope).visible()),
                    explicit: d.visible.is_some(),
                }
            };
            Def {
                name: slice(text, d.name_span).to_owned(),
                name_span: d.name_span,
                extent: d.extent,
                scope,
                reach,
                binding: Binding::Declared(Decl {
                    kind: d.kind,
                    body: d.body,
                    hidden_in_head: d.hidden_in_head,
                    written: d.written,
                }),
            }
        })
        .collect()
}

fn imported(scopes: &Scopes, text: &str, draft: &ImportDraft) -> Def {
    let scope = scopes.enclosing(draft.whole);
    Def {
        name: slice(text, draft.name_span).to_owned(),
        name_span: draft.name_span,
        extent: draft.whole,
        scope,
        reach: Reach::Lexical {
            visible: scopes.get(scope).visible(),
            explicit: false,
        },
        binding: Binding::Imported(Import {
            module: draft.module.clone(),
            item: draft.item.map(|s| slice(text, s).to_owned()),
        }),
    }
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

/// The references: no declaration site, nothing inside an ignored span, and the name of each
/// import as a reference to what it imports. An import that a `global`-like statement cancels
/// binds nothing, so its name stays a plain reference.
fn references(
    drafts: Vec<Ref>,
    ignore: &[Span],
    defs: &[Def],
    imports: &[ImportDraft],
) -> Vec<Ref> {
    let sites: HashMap<Span, LocalDef> = defs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name_span, LocalDef(i as u32)))
        .collect();
    let import_refs: HashMap<Span, LocalDef> = imports
        .iter()
        .filter_map(|i| Some((i.item.unwrap_or(i.name_span), *sites.get(&i.name_span)?)))
        .collect();
    let ignored = disjoint(ignore);
    let mut refs: Vec<Ref> = drafts
        .into_iter()
        .filter(|r| !sites.contains_key(&r.span) && !import_refs.contains_key(&r.span))
        .filter(|r| {
            let exempt = matches!(r.kind, RefKind::Named { .. } | RefKind::PathSegment { .. });
            exempt || !holds(&ignored, r.span)
        })
        .collect();
    refs.extend(import_refs.into_iter().map(|(span, binding)| Ref {
        span,
        kind: RefKind::ImportName { binding },
    }));
    refs.sort_by_key(|r| r.span);
    refs
}

/// The spans, sorted, with the overlapping ones joined.
fn disjoint(spans: &[Span]) -> Vec<Span> {
    let mut sorted = spans.to_vec();
    sorted.sort();
    let mut out: Vec<Span> = Vec::new();
    for span in sorted {
        match out.last_mut() {
            Some(last) if span.start < last.end => last.end = last.end.max(span.end),
            _ => out.push(span),
        }
    }
    out
}

/// One of the disjoint spans holds `span`.
fn holds(disjoint: &[Span], span: Span) -> bool {
    let after = disjoint.partition_point(|s| s.start <= span.start);
    after > 0 && disjoint[after - 1].contains(span)
}

fn index_of(scopes: &Scopes, defs: &[Def], refs: &[Ref]) -> Index {
    let mut index = Index::default();
    for (i, d) in defs.iter().enumerate() {
        let id = LocalDef(i as u32);
        index.by_name.entry(d.name.clone()).or_default().push(id);
        index.def_at.insert(d.name_span, id);
        if d.decl().is_some() && matches!(d.reach, Reach::Lexical { .. }) {
            index.by_extent.insert(d.extent, id);
        }
    }
    for (i, r) in refs.iter().enumerate() {
        let id = RefIndex(i as u32);
        index.ref_at.insert(r.span, id);
        if let RefKind::Qualified { whole, .. } = r.kind {
            index.qualified.insert(whole, id);
        }
    }
    for (i, s) in scopes.0.iter().enumerate() {
        index.scope_by_span.insert(s.span, ScopeId(i as u32));
    }
    index
}
