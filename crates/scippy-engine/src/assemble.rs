//! Drafts to facts: the one place that makes the scopes, the declarations, and the ids of a file.
//!
//! The extractor reports what each match said. This module merges the reports of one name,
//! places each name in a scope, and drops what the code cancels.

use std::collections::{BTreeMap, HashMap, HashSet};

use scippy_model::DeclKind;

use crate::binding_order::{hide_replaced, order_bindings};
use crate::exports::export_list;
use crate::facts::{
    ANY, BaseSite, Binding, Decl, Def, Expr, Extension, FIELDS, FileFacts, Glob, Import, Index,
    LocalDef, Narrow, Reach, Ref, RefIndex, RefKind, Scope, ScopeId, Scopes, TYPES, TypeParam,
    VALUES, Written,
};
use crate::span::{Cover, Span, containing, disjoint};
use crate::syntax::{DigestSpans, Tree};

/// A branch of a statement that runs one of its branches at most.
#[derive(Clone, Copy, Debug)]
pub struct Branch {
    pub statement: Span,
    pub span: Span,
    /// The branch runs when no other one does, so the statement always runs one.
    pub default: bool,
}

/// What the matches of the queries said about one file.
#[derive(Default)]
pub struct Drafts {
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
    /// Parameters at these spans are no receiver.
    pub not_receivers: Vec<Span>,
    pub exprs: BTreeMap<Span, Expr>,
    /// The built-in class of each expression that writes a value of one.
    pub literals: BTreeMap<Span, String>,
    pub narrows: Vec<Narrow>,
    pub type_params: Vec<TypeParam>,
    pub globs: Vec<Glob>,
    /// Loops: their code can run again.
    pub loops: Vec<Span>,
    /// Code that a macro can change.
    pub macro_reach: Vec<Span>,
    /// The branches of the statements that run one branch at most.
    pub branches: Vec<Branch>,
    /// The declarations that always bind their name anew.
    pub rebinds: Vec<Span>,
    /// Code that can bind nothing.
    pub maybe: Vec<Span>,
    /// A declaration with decorators: the span of the declaration, and the span with the decorators.
    pub decorated: Vec<(Span, Span)>,
    /// The declarations that something in their head builds, such as a metaclass.
    pub built: Vec<Span>,
    /// Code in these spans runs later than its place in the text says.
    pub deferred: Vec<Span>,
    pub exports: Vec<ExportDraft>,
    /// The names of modules with their own file, and the path that the code gives the file.
    pub module_files: Vec<(Span, Option<String>)>,
    pub extensions: Vec<Extension>,
    /// The extents of the declarations and the imports that are visible outside their module.
    pub public: Vec<Span>,
    /// The name that the file gives its unit.
    pub unit_name: Option<Span>,
    /// The blocks that add to a type which the file does not write.
    pub nameless: Vec<Span>,
}

pub struct ScopeDraft {
    pub span: Span,
    pub inner: Option<Span>,
    pub hide_from_children: bool,
    pub members: bool,
    pub in_order: bool,
    pub deferred: bool,
    pub qualified: bool,
    pub isolated: bool,
    pub hides_locals: bool,
    pub expression: bool,
}

/// The part of its scope in which a name is visible, when it is not the whole scope.
#[derive(Clone, Copy, Debug, Default)]
pub struct VisibleRange {
    pub from: Option<u32>,
    pub until: Option<u32>,
}

/// A part of an assignment to the list of exported names.
pub struct ExportDraft {
    pub source: Span,
    pub sequence: bool,
    pub element: Option<Span>,
    pub item: Option<Span>,
}

pub struct DefDraft {
    pub kind: DeclKind,
    pub name_span: Span,
    pub extent: Span,
    pub body: Option<Span>,
    pub visible: Option<Span>,
    pub owner: Option<Span>,
    pub member_of: Option<Span>,
    pub also_reference: bool,
    pub redeclares: bool,
    pub unnamed: bool,
    pub hidden_in_head: bool,
    /// The name binds in the nearest scope around it that is no part of an expression.
    pub outward: bool,
    pub written: Written,
    pub range: VisibleRange,
    /// The namespace, when it is not the one of the kind.
    pub namespace: Option<u8>,
}

pub struct ImportDraft {
    pub name_span: Span,
    /// The code writes no name: it comes from the target. `name_span` is then the module path.
    pub named_by_target: bool,
    pub whole: Span,
    pub module: String,
    pub item: Option<Span>,
}

/// Make the facts of a file of `text` from its drafts and its syntax tree.
pub(crate) fn assemble(text: &str, drafts: Drafts, tree: &Tree, separate_types: bool) -> FileFacts {
    assemble_parts(text, drafts, Some(tree), separate_types)
}

/// Make immutable facts from drafts with no syntax tree. A hand-written producer uses this
/// constructor: the same resolver reads the result as the facts of a parsed file.
///
/// The names of the declarations and imports and the module strings are part of the drafts, so
/// this reads `text` only for names of references that the drafts left empty and for the
/// exported list strings. No grammar and no syntax tree take part.
pub fn assemble_drafts(text: &str, drafts: Drafts) -> FileFacts {
    assemble_parts(text, drafts, None, false)
}

fn assemble_parts(
    text: &str,
    mut drafts: Drafts,
    tree: Option<&Tree>,
    separate_types: bool,
) -> FileFacts {
    let scopes = scopes_of(drafts.scopes, text.len());
    let (owned, plain): (Vec<DefDraft>, Vec<DefDraft>) = merged(declarations(
        drafts.defs,
        &drafts.undeclared,
        &drafts.not_receivers,
    ))
    .into_iter()
    .partition(|d| d.owner.is_some());
    let spans = |wanted: fn(&DefDraft) -> bool| -> HashSet<Span> {
        let drafts = plain.iter().filter(|d| wanted(d));
        drafts.map(|d| d.name_span).collect()
    };
    let redeclaring = spans(|d| d.redeclares);
    let also_references = spans(|d| d.also_reference);
    let mut defs = declared(&scopes, text, plain, separate_types);
    drop_redeclared(&mut defs, &redeclaring);
    defs.extend(drafts.imports.iter().map(|i| imported(&scopes, text, i)));
    // One pattern reads the name, and another one the path that the code gives.
    drafts
        .module_files
        .sort_by_key(|(name, path)| (*name, path.is_none()));
    drafts.module_files.dedup_by_key(|(name, _)| *name);
    let files = drafts.module_files.iter();
    defs.extend(files.map(|(name, path)| module_file(&scopes, text, *name, path)));
    if !drafts.public.is_empty() {
        let public: HashSet<Span> = drafts.public.iter().copied().collect();
        for def in &mut defs {
            def.public = public.contains(&def.extent) || public.contains(&def.name_span);
        }
        for glob in &mut drafts.globs {
            glob.public = public.contains(&glob.whole);
        }
    }
    for at in &drafts.unbind {
        let (name, here) = (slice(text, *at), scopes.at(at.start));
        defs.retain(|d| {
            !(d.name == name && d.scope == here && d.kind() != Some(DeclKind::Parameter))
        });
    }
    let members = members_of_receivers(&scopes, text, &defs, owned);
    defs.extend(members);
    defs.sort_by_key(|d| (d.name_span, d.kind().map(|k| k.code())));
    order_bindings(&scopes, &mut defs, &drafts.loops);
    hide_replaced(
        &scopes,
        &mut defs,
        &drafts.branches,
        &drafts.rebinds,
        &drafts.maybe,
    );
    summarize(&mut defs, &drafts.decorated, &drafts.built);
    if let Some(tree) = tree {
        digest(tree, text, &mut defs);
    }
    let imported_paths = imported_paths(&drafts.refs, &drafts.imports);
    let refs = references(
        text,
        drafts.refs,
        &drafts.ignore,
        &defs,
        &drafts.imports,
        &drafts.module_files,
        &also_references,
    );
    let mut index = index_of(&scopes, &defs, &refs);
    index.bases = base_sites(&defs, &drafts.exprs);
    for (i, glob) in drafts.globs.iter().enumerate() {
        let scope = scopes.enclosing(glob.whole);
        index.globs_in.entry(scope).or_default().push(i);
    }
    for (i, extension) in drafts.extensions.iter().enumerate() {
        for span in [extension.whole, extension.body] {
            if let Some(scope) = index.scope_by_span.get(&span) {
                index.extension_of.insert(*scope, i);
            }
        }
    }
    let names: Vec<String> = index.by_name.keys().cloned().collect();
    let mut facts = FileFacts {
        scopes,
        defs,
        refs,
        globs: drafts.globs,
        exprs: drafts.exprs,
        literals: drafts.literals,
        narrows: drafts.narrows,
        type_params: drafts.type_params,
        loops: disjoint(&drafts.loops),
        macro_reach: {
            let mut reach = drafts.macro_reach;
            reach.sort();
            reach.dedup();
            reach
        },
        deferred: disjoint(&drafts.deferred),
        exports: export_list(text, &drafts.exports),
        extensions: drafts.extensions,
        nameless: drafts.nameless,
        imported_paths,
        unit_name: drafts.unit_name.map(|s| (s, slice(text, s).to_owned())),
        syntax_error: tree.is_some_and(Tree::has_error),
        open: false,
        optional: Default::default(),
        index,
    };
    for name in &names {
        facts.index_visible(name);
    }
    facts
}

impl FileFacts {
    /// Construct facts from drafts without a syntax tree.
    pub fn from_drafts(text: &str, drafts: Drafts) -> Self {
        assemble_drafts(text, drafts)
    }
}

/// The scopes, the whole file first, each with its parent.
fn scopes_of(mut drafts: Vec<ScopeDraft>, len: usize) -> Scopes {
    drafts.push(ScopeDraft {
        span: Span::new(0, len),
        inner: None,
        hide_from_children: false,
        members: false,
        in_order: false,
        deferred: false,
        qualified: false,
        isolated: false,
        hides_locals: false,
        expression: false,
    });
    drafts.sort_by_key(|s| (s.span.start, std::cmp::Reverse(s.span.end)));
    drafts.dedup_by(|b, a| {
        let same = a.span == b.span;
        if same {
            a.inner = a.inner.or(b.inner);
            a.hide_from_children |= b.hide_from_children;
            a.members |= b.members;
            a.in_order |= b.in_order;
            a.deferred |= b.deferred;
            a.qualified |= b.qualified;
            a.isolated |= b.isolated;
            a.hides_locals |= b.hides_locals;
            a.expression |= b.expression;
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
            in_order: d.in_order,
            deferred: d.deferred,
            qualified: d.qualified,
            isolated: d.isolated,
            hides_locals: d.hides_locals,
            expression: d.expression,
        });
        open.push(i);
    }
    Scopes(scopes)
}

/// The drafts of the names that declare something. A parameter that the pack says is no receiver
/// has no receiver.
fn declarations(
    drafts: Vec<DefDraft>,
    undeclared: &[Span],
    not_receivers: &[Span],
) -> Vec<DefDraft> {
    let undeclared: HashSet<Span> = undeclared.iter().copied().collect();
    let not_receivers: HashSet<Span> = not_receivers.iter().copied().collect();
    drafts
        .into_iter()
        .filter(|d| !undeclared.contains(&d.name_span))
        .map(|mut d| {
            if not_receivers.contains(&d.name_span) {
                d.written.receiver = None;
            }
            d
        })
        .collect()
}

/// One draft for each name and kind, in the order of the file. Each query adds the facts that it
/// knows. Later steps choose between equal bindings by their order, so it must not vary.
fn merged(drafts: Vec<DefDraft>) -> Vec<DefDraft> {
    let mut by_key: BTreeMap<(Span, DeclKind), DefDraft> = BTreeMap::new();
    for d in drafts {
        match by_key.entry((d.name_span, d.kind)) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(d);
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => merge(slot.get_mut(), d),
        }
    }
    by_key.into_values().collect()
}

fn merge(into: &mut DefDraft, other: DefDraft) {
    into.body = into.body.or(other.body);
    into.visible = into.visible.or(other.visible);
    into.owner = into.owner.or(other.owner);
    into.member_of = into.member_of.or(other.member_of);
    into.also_reference |= other.also_reference;
    into.redeclares |= other.redeclares;
    into.unnamed |= other.unnamed;
    into.hidden_in_head |= other.hidden_in_head;
    into.outward |= other.outward;
    // Of several places after which the name is visible, the first one counts.
    into.range.from = into.range.from.into_iter().chain(other.range.from).min();
    into.range.until = into.range.until.or(other.range.until);
    into.namespace = into.namespace.or(other.namespace);
    let (a, b) = (&mut into.written, other.written);
    a.ty = a.ty.or(b.ty);
    a.iter = a.iter.or(b.iter);
    a.enter = a.enter.or(b.enter);
    a.returns = a.returns.or(b.returns);
    a.receiver = a.receiver.or(b.receiver);
    a.packing = a.packing.or(b.packing);
    a.element = a.element.or(b.element);
    a.pattern = a.pattern.take().or(b.pattern);
    a.merged_bases |= b.merged_bases;
    a.positional_only |= b.positional_only;
    a.is_async |= b.is_async;
    a.takes = a.takes.max(b.takes);
    a.property |= b.property;
    for (mine, theirs) in [
        (&mut a.values, b.values),
        (&mut a.bases, b.bases),
        (&mut a.bounds, b.bounds),
        (&mut a.parts, b.parts),
    ] {
        mine.extend(theirs);
        mine.sort();
        mine.dedup();
    }
}

fn declared(scopes: &Scopes, text: &str, drafts: Vec<DefDraft>, separate_types: bool) -> Vec<Def> {
    drafts
        .into_iter()
        .map(|d| {
            let mut scope = scopes.enclosing(d.extent);
            if d.outward {
                let mut around = scopes.chain(scope);
                scope = around
                    .find(|s| !scopes.get(*s).expression)
                    .unwrap_or(ScopeId::ROOT);
            }
            let mut visible = d.visible.unwrap_or(scopes.get(scope).visible());
            visible.start = visible.start.max(d.range.from.unwrap_or(0));
            visible.end = visible.end.min(d.range.until.unwrap_or(u32::MAX));
            let ranged = d.range.from.is_some() || d.range.until.is_some();
            let explicit = d.visible.is_some() || ranged;
            let member = d.member_of.is_some() || scopes.get(scope).qualified && !explicit;
            let reach = if member {
                Reach::Member
            } else {
                Reach::Lexical {
                    visible,
                    explicit,
                    from: visible.start,
                    repeat: None,
                }
            };
            let namespace = match d.kind {
                _ if !separate_types => VALUES,
                kind => d.namespace.unwrap_or(namespace_of(kind)),
            };
            def_of(text, d, scope, reach, namespace)
        })
        .collect()
}

/// The namespace of the names of a kind, in a language that keeps types and values apart.
fn namespace_of(kind: DeclKind) -> u8 {
    match kind {
        DeclKind::Class
        | DeclKind::Interface
        | DeclKind::Enum
        | DeclKind::TypeAlias
        | DeclKind::TypeParameter
        | DeclKind::Namespace => TYPES,
        DeclKind::Field => FIELDS,
        _ => VALUES,
    }
}

fn def_of(text: &str, d: DefDraft, scope: ScopeId, reach: Reach, namespace: u8) -> Def {
    Def {
        // A name that no code can write, for a declaration that has none.
        name: match d.unnamed {
            true => format!("@{}", d.name_span.start),
            false => slice(text, d.name_span).to_owned(),
        },
        name_span: d.name_span,
        extent: d.extent,
        scope,
        namespace,
        public: false,
        reach,
        hidden: Vec::new(),
        replaced: false,
        member_of: d.member_of,
        binding: Binding::Declared(Decl {
            kind: d.kind,
            body: d.body,
            hidden_in_head: d.hidden_in_head,
            unnamed: d.unnamed,
            built: false,
            summary: d.extent,
            digests: None,
            written: d.written,
        }),
    }
}

/// A declaration that only declares when its scope has no earlier binding of the name. The
/// reference that stays at its name reads the earlier one.
fn drop_redeclared(defs: &mut Vec<Def>, redeclaring: &HashSet<Span>) {
    if redeclaring.is_empty() {
        return;
    }
    let mut first: HashMap<(ScopeId, u8, String), u32> = HashMap::new();
    // A member of a type is no binding of its scope.
    for def in defs.iter().filter(|d| d.member_of.is_none()) {
        let key = (def.scope, def.namespace, def.name.clone());
        let at = first.entry(key).or_insert(def.name_span.start);
        *at = (*at).min(def.name_span.start);
    }
    defs.retain(|def| {
        let key = (def.scope, def.namespace, def.name.clone());
        !redeclaring.contains(&def.name_span)
            || first.get(&key).is_none_or(|at| *at == def.name_span.start)
    });
}

/// The members that methods declare through their receiver. The identifier of a declaration
/// must name the receiver of a method: the first parameter of a function in a class, which the
/// pack marks. The member then belongs to the class of that method. Any other identifier
/// declares nothing, such as the first parameter of a function inside a method.
fn members_of_receivers(
    scopes: &Scopes,
    text: &str,
    defs: &[Def],
    drafts: Vec<DefDraft>,
) -> Vec<Def> {
    let mut named: HashMap<&str, Vec<(Span, &Def)>> = HashMap::new();
    for def in defs {
        if let Reach::Lexical { visible, .. } = def.reach {
            named.entry(&def.name).or_default().push((visible, def));
        }
    }
    let by_name: HashMap<&str, Cover<&Def>> =
        named.into_iter().map(|(n, d)| (n, Cover::new(d))).collect();
    drafts
        .into_iter()
        .filter_map(|d| {
            let owner = d.owner?;
            let class = receiver_class(scopes, &by_name, slice(text, owner), owner)?;
            Some(def_of(text, d, class, Reach::Member, VALUES))
        })
        .collect()
}

/// The scope of the class whose method has the receiver that `name` names at `at`. Of several
/// bindings in one scope, the last one before `at` counts: a method can clear its receiver at
/// the end, as in `self = None`.
fn receiver_class(
    scopes: &Scopes,
    by_name: &HashMap<&str, Cover<&Def>>,
    name: &str,
    at: Span,
) -> Option<ScopeId> {
    let around = by_name.get(name)?.holding(at.start).into_iter();
    let seen = around.filter_map(|d| match d.reach {
        Reach::Lexical { visible, .. } if d.name_span.start <= at.start => Some((visible, d)),
        _ => None,
    });
    let (_, binding) = seen.max_by_key(|(visible, d)| {
        (
            visible.start,
            std::cmp::Reverse(visible.end),
            d.name_span.start,
        )
    })?;
    binding.written()?.receiver?;
    let class = scopes.get(binding.scope).parent?;
    scopes.get(class).members.then_some(class)
}

fn imported(scopes: &Scopes, text: &str, draft: &ImportDraft) -> Def {
    let scope = scopes.enclosing(draft.whole);
    Def {
        name: slice(text, draft.name_span).to_owned(),
        name_span: draft.name_span,
        extent: draft.whole,
        scope,
        namespace: ANY,
        public: false,
        reach: whole_scope(scopes, scope),
        hidden: Vec::new(),
        replaced: false,
        member_of: None,
        binding: Binding::Imported(Import {
            module: draft.module.clone(),
            item: draft.item.map(|s| slice(text, s).to_owned()),
            named_by_target: draft.named_by_target,
        }),
    }
}

/// A name that every part of its scope sees.
fn whole_scope(scopes: &Scopes, scope: ScopeId) -> Reach {
    let visible = scopes.get(scope).visible();
    Reach::Lexical {
        visible,
        explicit: false,
        from: visible.start,
        repeat: None,
    }
}

fn module_file(scopes: &Scopes, text: &str, name: Span, path: &Option<String>) -> Def {
    let scope = scopes.enclosing(name);
    Def {
        name: slice(text, name).to_owned(),
        name_span: name,
        extent: name,
        scope,
        namespace: TYPES,
        public: false,
        reach: whole_scope(scopes, scope),
        hidden: Vec::new(),
        replaced: false,
        member_of: None,
        binding: Binding::ModuleFile { path: path.clone() },
    }
}

/// A declaration with decorators has a summary that starts at the first decorator.
fn summarize(defs: &mut [Def], decorated: &[(Span, Span)], built: &[Span]) {
    let outer: HashMap<Span, Span> = decorated.iter().copied().collect();
    let built: HashSet<Span> = built.iter().copied().collect();
    for def in defs {
        if let Binding::Declared(decl) = &mut def.binding {
            let whole = outer.get(&def.extent);
            decl.summary = *whole.unwrap_or(&decl.summary);
            decl.built = whole.is_some() || built.contains(&def.extent);
        }
    }
}

/// The digests of the declarations that have a body.
fn digest(tree: &Tree, text: &str, defs: &mut [Def]) {
    let with_body: Vec<(usize, DigestSpans)> = defs
        .iter()
        .enumerate()
        .filter_map(|(i, d)| {
            let body = d.decl()?.body?;
            let spans = DigestSpans {
                extent: d.extent,
                name: d.name_span,
                owner: d.member_of,
                body,
            };
            Some((i, spans))
        })
        .collect();
    let spans: Vec<DigestSpans> = with_body.iter().map(|(_, s)| *s).collect();
    for ((i, _), digests) in with_body.iter().zip(tree.digests(text, &spans)) {
        if let Binding::Declared(decl) = &mut defs[*i].binding {
            decl.digests = Some(digests);
        }
    }
}

/// The references that name the bases in the head of each class, in the order of the head. The
/// reference of a base is its last name: `Base` in `Base[T]`, and `Base` in `pkg.Base`.
fn base_sites(defs: &[Def], exprs: &BTreeMap<Span, Expr>) -> HashMap<Span, BaseSite> {
    let mut sites = HashMap::new();
    for (i, def) in defs.iter().enumerate() {
        let Some(written) = def.written() else {
            continue;
        };
        for (index, base) in written.bases.iter().enumerate() {
            let (head, arguments) = match exprs.get(base) {
                Some(Expr::Index { head, .. }) => (*head, true),
                _ => (*base, false),
            };
            let name = match exprs.get(&head) {
                Some(Expr::Attr { member, .. }) => *member,
                _ => head,
            };
            sites.insert(
                name,
                BaseSite {
                    class: LocalDef(i as u32),
                    index: index as u32,
                    arguments,
                },
            );
        }
    }
    sites
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

/// The module paths of the import statements: the path up to each segment, and the module of
/// each import.
fn imported_paths(refs: &[Ref], imports: &[ImportDraft]) -> HashSet<String> {
    let prefixes = refs.iter().filter_map(|r| match &r.kind {
        RefKind::PathSegment { prefix, .. } => Some(prefix.clone()),
        _ => None,
    });
    prefixes
        .chain(imports.iter().map(|i| i.module.clone()))
        .collect()
}

/// The references: no declaration site, unless the declaration is a reference too, nothing inside
/// an ignored span, and the name of each import as a reference to what it imports. An import that
/// a `global`-like statement cancels binds nothing, so its name stays a plain reference.
fn references(
    text: &str,
    drafts: Vec<Ref>,
    ignore: &[Span],
    defs: &[Def],
    imports: &[ImportDraft],
    module_files: &[(Span, Option<String>)],
    also_references: &HashSet<Span>,
) -> Vec<Ref> {
    let sites: HashMap<Span, LocalDef> = defs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name_span, LocalDef(i as u32)))
        .collect();
    let import_refs: HashMap<Span, LocalDef> = imports
        .iter()
        .filter_map(|i| Some((i.item.unwrap_or(i.name_span), *sites.get(&i.name_span)?)))
        .chain(
            module_files
                .iter()
                .filter_map(|(name, _)| Some((*name, *sites.get(name)?))),
        )
        .collect();
    let ignored = disjoint(ignore);
    let mut refs: Vec<Ref> = drafts
        .into_iter()
        .filter(|r| !sites.contains_key(&r.span) || also_references.contains(&r.span))
        .filter(|r| !import_refs.contains_key(&r.span))
        .filter(|r| {
            let exempt = matches!(r.kind, RefKind::Named { .. } | RefKind::PathSegment { .. });
            exempt || containing(&ignored, r.span).is_none()
        })
        .map(|mut r| {
            if r.name.is_empty() {
                r.name = slice(text, r.span).to_owned();
            }
            r
        })
        .collect();
    refs.extend(import_refs.into_iter().map(|(span, binding)| Ref {
        span,
        name: slice(text, span).to_owned(),
        namespace: ANY,
        kind: RefKind::ImportName { binding },
    }));
    refs.sort_by_key(|r| r.span);
    refs
}

fn index_of(scopes: &Scopes, defs: &[Def], refs: &[Ref]) -> Index {
    let mut index = Index::default();
    for (i, d) in defs.iter().enumerate() {
        let id = LocalDef(i as u32);
        index.by_name.entry(d.name.clone()).or_default().push(id);
        index.def_at.insert(d.name_span, id);
        if !matches!(d.binding, Binding::Imported(_)) {
            let names = index.in_scope.entry(d.scope).or_default();
            names.entry(d.name.clone()).or_default().push(id);
        }
        if d.kind() == Some(DeclKind::Parameter) {
            index.parameters.entry(d.scope).or_default().push(id);
        }
        let lexical = matches!(d.reach, Reach::Lexical { .. });
        if d.decl().is_some() && (lexical || d.member_of.is_some()) {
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
    for (i, d) in defs.iter().enumerate() {
        let body = d.decl().and_then(|decl| decl.body);
        if let Some(scope) = body.and_then(|b| index.scope_by_span.get(&b)) {
            index.owner_of.insert(*scope, LocalDef(i as u32));
        }
    }
    index
}
