//! Matches to drafts: run the queries of a pack on a tree and report what each match says.
//!
//! The extractor reads rules and spans. It holds no language knowledge, and it never fails: the
//! load of the pack proved that each rule finds its captures in every match.

use std::collections::{BTreeMap, BTreeSet};

use scippy_model::DeclKind;

use crate::assemble::{
    Branch, DefDraft, Drafts, ExportDraft, ImportDraft, ScopeDraft, VisibleRange,
};
use crate::capture::{
    BindsRule, DefinitionRule, ExprRule, MemberRule, RangeRule, Rule, ScopedRule,
};
use crate::facts::{
    ANY, Expr, Extension, FIELDS, Glob, LABELS, Narrow, Ref, RefKind, TYPES, TypeParam, VALUES,
    Written,
};
use crate::pack::Pack;
use crate::span::Span;
use crate::syntax::{ImportEnd, Match, Tree};

/// What the queries of `pack` say about a file.
pub(crate) fn extract(pack: &Pack, tree: &Tree, text: &str) -> Drafts {
    let mut out = Collector::new(pack, tree);
    pack.queries
        .for_each_match(tree, text, 0, |rule, m| out.take(rule, &m, text));
    out.read_embedded(text);
    out.finish(text)
}

struct Collector<'a> {
    pack: &'a Pack,
    tree: &'a Tree,
    drafts: Drafts,
    refs: BTreeMap<Span, (RefKind, u8)>,
    /// The names of each path of names, by the span of the path.
    paths: BTreeMap<Span, Vec<Span>>,
    /// The texts of strings that hold code.
    embedded: Vec<Span>,
    /// What the head of each extension block with type arguments says, by the block.
    heads: BTreeMap<Span, Head>,
}

/// The parameters that an extension block declares, and the type that it extends.
#[derive(Default)]
struct Head {
    parameters: Vec<Span>,
    /// The type without its arguments.
    base: Option<Span>,
    /// The arguments that name something.
    arguments: BTreeSet<Span>,
}

impl Head {
    /// The type without its arguments, when each argument is another parameter of the block.
    fn every_form(&self, text: &str) -> Option<Span> {
        let mut free: BTreeSet<&str> = self.parameters.iter().map(|p| slice(text, *p)).collect();
        // A parameter that is taken out cannot stand for a second argument.
        let mut arguments = self.arguments.iter();
        let all = arguments.all(|a| free.remove(slice(text, *a)));
        self.base.filter(|_| all)
    }
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

/// How specific a reference is. A more specific reference replaces a less specific one.
fn rank(kind: &RefKind) -> u8 {
    match kind {
        RefKind::ImportName { .. } => 0,
        RefKind::Plain => 1,
        RefKind::Member => 2,
        RefKind::Qualified { .. } | RefKind::Scoped { .. } => 3,
        RefKind::Named { .. } | RefKind::Field { .. } | RefKind::PathSegment { .. } => 4,
    }
}

impl<'a> Collector<'a> {
    fn new(pack: &'a Pack, tree: &'a Tree) -> Self {
        Self {
            pack,
            tree,
            drafts: Drafts::default(),
            refs: BTreeMap::new(),
            paths: BTreeMap::new(),
            embedded: Vec::new(),
            heads: BTreeMap::new(),
        }
    }

    fn take(&mut self, rule: &Rule, m: &Match, text: &str) {
        match rule {
            Rule::Scope(r) => self.drafts.scopes.push(ScopeDraft {
                span: m.one(r.whole),
                inner: r.inner.map(|s| m.one(s)),
                hide_from_children: r.hide_from_children,
                members: r.members,
                in_order: r.in_order,
                deferred: r.deferred,
                qualified: r.qualified,
                isolated: r.isolated,
                hides_locals: r.hides_locals,
                expression: r.expression,
            }),
            Rule::Definition(r) => {
                let mut draft = definition(r, m);
                if r.element_by_position {
                    draft.written.element = self.tree.place_among_siblings(draft.name_span);
                }
                if draft.also_reference || draft.redeclares {
                    self.offer(draft.name_span, RefKind::Plain);
                }
                self.drafts.defs.push(draft);
            }
            Rule::Import(r) => {
                let module = m.one(r.module);
                self.drafts.imports.push(ImportDraft {
                    name_span: r.name.map_or(module, |s| m.one(s)),
                    named_by_target: r.name.is_none(),
                    whole: m.one(r.whole),
                    module: slice(text, module).to_owned(),
                    item: r.item.and_then(|s| m.first(s)),
                });
            }
            Rule::Glob { module } => self.drafts.globs.push(Glob {
                module: slice(text, m.one(*module)).to_owned(),
                whole: m.one(*module),
                public: false,
            }),
            Rule::ImportTree(slot) => self.import_tree(m.one(*slot), text),
            Rule::ModuleFile { name, path } => self.drafts.module_files.push((
                m.one(*name),
                path.and_then(|p| m.first(p))
                    .map(|p| slice(text, p).to_owned()),
            )),
            Rule::Extension {
                whole,
                body,
                ty,
                interface,
            } => self.drafts.extensions.push(Extension {
                whole: m.one(*whole),
                body: m.one(*body),
                ty: m.one(*ty),
                named: m.one(*ty),
                interface: interface.and_then(|i| m.first(i)),
            }),
            Rule::ExtensionParameter { block, name } => {
                let head = self.heads.entry(m.one(*block)).or_default();
                head.parameters.push(m.one(*name));
            }
            Rule::ExtensionArgument {
                block,
                base,
                argument,
                elided,
            } => {
                let head = self.heads.entry(m.one(*block)).or_default();
                head.base = Some(m.one(*base));
                let argument = m.one(*argument);
                if elided.as_deref() != Some(slice(text, argument)) {
                    head.arguments.insert(argument);
                }
            }
            Rule::Public(slot) => self.drafts.public.push(m.one(*slot)),
            Rule::UnitName(slot) => {
                // The name declares nothing and refers to nothing.
                let span = m.one(*slot);
                self.drafts.unit_name.get_or_insert(span);
                self.drafts.ignore.push(span);
                self.drafts.undeclared.push(span);
            }
            Rule::Scoped(r) => self.scoped(r, m),
            Rule::Plain(slot) => self.offer(m.one(*slot), RefKind::Plain),
            Rule::PlainType(slot) => self.offer_ns(m.one(*slot), RefKind::Plain, TYPES),
            Rule::PlainAny(slot) => self.offer_ns(m.one(*slot), RefKind::Plain, ANY),
            Rule::PlainLabel(slot) => self.offer_ns(m.one(*slot), RefKind::Plain, LABELS),
            Rule::Member(r) => self.member(r, m),
            Rule::Named { name, callee } => {
                let kind = RefKind::Named {
                    callee: m.one(*callee),
                };
                self.offer(m.one(*name), kind);
            }
            Rule::Field { name, of } => {
                let kind = RefKind::Field { of: m.one(*of) };
                self.offer(m.one(*name), kind);
            }
            Rule::PathSegment {
                segment,
                module,
                dots,
            } => {
                let (segment, module) = (m.one(*segment), m.one(*module));
                let dots = dots.and_then(|d| m.first(d)).map_or("", |d| slice(text, d));
                let prefix = format!(
                    "{dots}{}",
                    slice(text, Span::new(module.start as usize, segment.end as usize))
                );
                self.offer(segment, RefKind::PathSegment { prefix, tree: None });
            }
            Rule::Ignore(slot) => self.drafts.ignore.push(m.one(*slot)),
            Rule::Unbind(slot) => self.drafts.unbind.push(m.one(*slot)),
            Rule::NoDefinition(slot) => self.drafts.undeclared.push(m.one(*slot)),
            Rule::Loop(slot) => self.drafts.loops.push(m.one(*slot)),
            Rule::Choice {
                whole,
                branch,
                default,
            } => self.drafts.branches.push(Branch {
                statement: m.one(*whole),
                span: m.one(*branch),
                default: *default,
            }),
            Rule::Rebinds(slot) => self.drafts.rebinds.push(m.one(*slot)),
            Rule::Built(slot) => self.drafts.built.push(m.one(*slot)),
            Rule::Maybe(slot) => self.drafts.maybe.push(m.one(*slot)),
            Rule::Binds(r) => self.binds(r, m, text),
            Rule::NoReceiver(slot) => self.drafts.not_receivers.push(m.one(*slot)),
            Rule::Embedded(slot) => self.embedded.push(m.one(*slot)),
            Rule::Dotted { whole, segment } => {
                self.paths
                    .entry(m.one(*whole))
                    .or_default()
                    .push(m.one(*segment));
            }
            Rule::Deferred(slot) => self.drafts.deferred.push(m.one(*slot)),
            Rule::Literal { whole, class } => {
                self.drafts.literals.insert(m.one(*whole), class.clone());
            }
            Rule::Decorated { whole, definition } => self
                .drafts
                .decorated
                .push((m.one(*definition), m.one(*whole))),
            Rule::Export(r) => self.drafts.exports.push(ExportDraft {
                source: m.one(r.source),
                sequence: r.sequence.is_some(),
                element: r.element.and_then(|s| m.first(s)),
                item: r.item.and_then(|s| m.first(s)),
            }),
            Rule::Expr(r) => self.expression(r, m, text),
            Rule::Narrow {
                name,
                ty,
                range,
                after,
            } => {
                let whole = m.one(*range);
                let range = after.map_or(whole, |a| {
                    Span::new(m.one(a).end as usize, whole.end as usize)
                });
                self.drafts.narrows.push(Narrow {
                    name: slice(text, m.one(*name)).to_owned(),
                    ty: m.one(*ty),
                    range,
                });
            }
            Rule::TypeParam { name, ty, range } => self.drafts.type_params.push(TypeParam {
                name: slice(text, m.one(*name)).to_owned(),
                bound: m.one(*ty),
                range: m.one(*range),
            }),
        }
    }

    /// The code in the strings that the pack marks. A string with an escape, or code that does not
    /// parse, gives nothing: the span of a name in it would not be certain. The references and the
    /// expressions of the code get their spans in the file.
    fn read_embedded(&mut self, text: &str) {
        for string in std::mem::take(&mut self.embedded) {
            if !self.tree.is_plain(string) {
                continue;
            }
            let code = slice(text, string);
            let Some(tree) = Tree::parse(&self.pack.grammar, code).filter(|t| !t.has_error())
            else {
                continue;
            };
            let pack = self.pack;
            pack.queries
                .for_each_match(&tree, code, string.start, |rule, m| {
                    self.take_reading(rule, &m, text)
                });
        }
    }

    /// The rules that read names. Code in a string declares nothing.
    fn take_reading(&mut self, rule: &Rule, m: &Match, text: &str) {
        if matches!(
            rule,
            Rule::Plain(_) | Rule::PlainType(_) | Rule::Member(_) | Rule::Expr(_)
        ) {
            self.take(rule, m, text);
        }
    }

    /// Each name after the first reads a member of the names before it. The expression of the
    /// names up to one name is known to the type layer, as for an attribute.
    fn dotted(&mut self, names: &[Span]) {
        let Some(first) = names.first() else {
            return;
        };
        for (i, member) in names.iter().enumerate().skip(1) {
            let object = Span::new(first.start as usize, names[i - 1].end as usize);
            let whole = Span::new(first.start as usize, member.end as usize);
            self.drafts.exprs.insert(
                whole,
                Expr::Attr {
                    head: object,
                    member: *member,
                },
            );
            self.offer(*member, RefKind::Qualified { object, whole });
        }
    }

    fn scoped(&mut self, rule: &ScopedRule, m: &Match) {
        let name = m.one(rule.name);
        let scope = rule.scope.and_then(|s| m.first(s));
        if let (Some(whole), Some(head)) = (rule.whole.and_then(|w| m.first(w)), scope) {
            self.drafts
                .exprs
                .insert(whole, Expr::Attr { head, member: name });
        }
        let own = rule.own;
        self.offer_ns(name, RefKind::Scoped { scope, own }, rule.namespace);
    }

    /// The imports of a tree of paths. Every name of a path is a segment, and the last one is the
    /// item that the import binds.
    fn import_tree(&mut self, tree: Span, text: &str) {
        let (Some(kinds), Some(paths), Some(modules)) =
            (&self.pack.import_tree, &self.pack.paths, &self.pack.modules)
        else {
            return;
        };
        let read = |name: &Option<Span>| name.map_or("", |span| slice(text, span));
        let is_word = |text: &str| {
            [&modules.root, &modules.current, &modules.parent]
                .iter()
                .any(|word| *word == text)
        };
        for path in self.tree.import_tree(tree, kinds) {
            let mut names = path.names;
            // `a::{self}` imports `a`.
            if path.end != ImportEnd::Glob
                && names.len() > 1
                && read(&names[names.len() - 1]) == modules.current
            {
                names.pop();
            }
            let joined = |upto: usize| {
                names[..upto]
                    .iter()
                    .map(read)
                    .collect::<Vec<_>>()
                    .join(&paths.separator)
            };
            let mut segments = names.len();
            match path.end {
                ImportEnd::Glob => self.drafts.globs.push(Glob {
                    module: joined(names.len()),
                    whole: tree,
                    public: false,
                }),
                ImportEnd::Name(alias) => {
                    let Some(Some(item)) = names.last().copied() else {
                        continue;
                    };
                    let name_span = alias.unwrap_or(item);
                    // A name that no code can use, or a word such as `crate`, binds nothing.
                    if slice(text, name_span) != "_" && !is_word(slice(text, name_span)) {
                        segments -= 1;
                        self.drafts.imports.push(ImportDraft {
                            name_span,
                            named_by_target: false,
                            whole: tree,
                            module: joined(names.len() - 1),
                            item: Some(item),
                        });
                    }
                }
            }
            for (i, name) in names.iter().enumerate().take(segments) {
                if let Some(span) = name.filter(|s| !is_word(slice(text, *s))) {
                    let kind = RefKind::PathSegment {
                        prefix: joined(i + 1),
                        tree: Some(tree),
                    };
                    self.offer_ns(span, kind, TYPES);
                }
            }
        }
    }

    /// Every name of a target is a variable.
    fn binds(&mut self, rule: &BindsRule, m: &Match, text: &str) {
        let Some(targets) = &self.pack.targets else {
            return;
        };
        let names = self.tree.leaves(
            m.one(rule.target),
            &targets.containers,
            &targets.leaves,
            &targets.skip,
        );
        for name in names {
            let constant = slice(text, name).starts_with(char::is_uppercase);
            if targets.uppercase_is_constant && constant {
                continue;
            }
            self.drafts.defs.push(DefDraft {
                kind: DeclKind::Variable,
                name_span: name,
                extent: name,
                body: None,
                visible: None,
                owner: None,
                member_of: None,
                also_reference: false,
                redeclares: false,
                unnamed: false,
                hidden_in_head: false,
                outward: false,
                written: Written {
                    values: rule.value.and_then(|v| m.first(v)).into_iter().collect(),
                    ..Written::default()
                },
                range: range(&rule.range, m),
                namespace: None,
            });
        }
    }

    fn member(&mut self, rule: &MemberRule, m: &Match) {
        match rule {
            MemberRule::Bare { name } => self.offer(m.one(*name), RefKind::Member),
            MemberRule::Qualified {
                name,
                object,
                whole,
            } => {
                let kind = RefKind::Qualified {
                    object: m.one(*object),
                    whole: m.one(*whole),
                };
                self.offer(m.one(*name), kind);
            }
        }
    }

    fn offer(&mut self, span: Span, kind: RefKind) {
        self.offer_ns(span, kind, VALUES);
    }

    fn offer_ns(&mut self, span: Span, kind: RefKind, namespace: u8) {
        // The general pattern takes every name as a value. A pattern that says more wins.
        // A call of a part of the own type says more than the name after the dot alone.
        let weight = |kind: &RefKind, namespace: u8| match kind {
            RefKind::Scoped { own: true, .. } => (rank(kind), FIELDS - namespace),
            _ => (rank(kind), namespace),
        };
        let kept = self
            .refs
            .get(&span)
            .is_some_and(|(old, old_ns)| weight(old, *old_ns) >= weight(&kind, namespace));
        if !kept {
            self.refs.insert(span, (kind, namespace));
        }
    }

    fn expression(&mut self, rule: &ExprRule, m: &Match, _text: &str) {
        let args = |slot: &Option<crate::syntax::Slot>| -> Vec<Span> {
            slot.iter().flat_map(|s| m.all(*s)).collect()
        };
        let (rule, builtin) = match rule {
            ExprRule::Builtin { name, value } => (value.as_ref(), Some(*name)),
            other => (other, None),
        };
        let (whole, expr) = match rule {
            ExprRule::Attr {
                whole,
                head,
                member,
            } => (
                *whole,
                Expr::Attr {
                    head: m.one(*head),
                    member: m.one(*member),
                },
            ),
            ExprRule::Call { whole, head } => (*whole, Expr::Call { head: m.one(*head) }),
            ExprRule::Await { whole, head } => (*whole, Expr::Await { head: m.one(*head) }),
            ExprRule::Wrap { whole, head } => (*whole, Expr::Wrap { head: m.one(*head) }),
            ExprRule::Slice { whole, head } => (*whole, Expr::Slice { head: m.one(*head) }),
            ExprRule::Element { whole, head, key } => (
                *whole,
                Expr::Element {
                    head: m.one(*head),
                    key: *key,
                },
            ),
            ExprRule::Index {
                whole,
                head,
                args: a,
            } => (
                *whole,
                Expr::Index {
                    head: m.one(*head),
                    args: args(a),
                },
            ),
            ExprRule::Union { whole, args: a } => (*whole, Expr::Union(args(a))),
            ExprRule::Tuple { whole, args: a } => (*whole, Expr::Tuple(args(a))),
            ExprRule::Str { whole, text: t } => (*whole, Expr::Str { content: m.one(*t) }),
            ExprRule::None { whole } => (*whole, Expr::None),
            ExprRule::Cast { whole, head } => (*whole, Expr::Cast { ty: m.one(*head) }),
            ExprRule::Container {
                whole,
                class,
                args: a,
            } => (
                *whole,
                Expr::Container {
                    class: class.clone(),
                    args: args(a),
                },
            ),
            ExprRule::Builtin { .. } => return,
        };
        let expr = match builtin {
            Some(name) => Expr::Builtin {
                name: m.one(name),
                value: Box::new(expr),
            },
            None => expr,
        };
        match self.drafts.exprs.get_mut(&m.one(whole)) {
            Some(old) => absorb(old, expr),
            None => {
                self.drafts.exprs.insert(m.one(whole), expr);
            }
        }
    }

    fn finish(mut self, text: &str) -> Drafts {
        for extension in &mut self.drafts.extensions {
            let head = self.heads.get(&extension.whole);
            if let Some(base) = head.and_then(|h| h.every_form(text)) {
                extension.named = base;
            }
        }
        for mut names in std::mem::take(&mut self.paths).into_values() {
            names.sort();
            names.dedup();
            self.dotted(&names);
        }
        self.drafts.refs = self
            .refs
            .into_iter()
            .map(|(span, (kind, namespace))| Ref {
                span,
                name: String::new(),
                namespace,
                kind,
            })
            .collect();
        self.drafts
    }
}

/// Several matches of one node name its arguments one by one. A slice says more than the index
/// that the same node is, and a written type of a value, or a built-in callee, says more than the
/// call that the node is.
fn absorb(old: &mut Expr, new: Expr) {
    if matches!(
        new,
        Expr::Slice { .. } | Expr::Cast { .. } | Expr::Builtin { .. }
    ) {
        *old = new;
        return;
    }
    let (
        Expr::Index { args: mine, .. }
        | Expr::Container { args: mine, .. }
        | Expr::Union(mine)
        | Expr::Tuple(mine),
        Expr::Index { args: theirs, .. }
        | Expr::Container { args: theirs, .. }
        | Expr::Union(theirs)
        | Expr::Tuple(theirs),
    ) = (old, new)
    else {
        return;
    };
    for arg in theirs {
        if !mine.contains(&arg) {
            mine.push(arg);
        }
    }
}

fn range(rule: &RangeRule, m: &Match) -> VisibleRange {
    let end = |slot: Option<crate::syntax::Slot>| slot.and_then(|s| m.first(s)).map(|s| s.end);
    VisibleRange {
        from: end(rule.after),
        until: end(rule.until),
    }
}

fn definition(rule: &DefinitionRule, m: &Match) -> DefDraft {
    let first = |slot: Option<crate::syntax::Slot>| slot.and_then(|s| m.first(s));
    DefDraft {
        kind: rule.kind,
        name_span: m.one(rule.name),
        extent: m.one(rule.whole),
        body: first(rule.body),
        visible: first(rule.visible),
        owner: rule.owner.map(|slot| m.one(slot)),
        member_of: first(rule.member_of),
        also_reference: rule.also_reference,
        redeclares: rule.redeclares,
        unnamed: rule.unnamed,
        hidden_in_head: rule.hidden_in_head,
        outward: rule.outward,
        written: Written {
            ty: first(rule.ty),
            values: first(rule.value).into_iter().collect(),
            iter: first(rule.iter),
            bounds: first(rule.bound).into_iter().collect(),
            enter: first(rule.enter),
            returns: first(rule.returns),
            bases: first(rule.base).into_iter().collect(),
            merged_bases: rule.merged_bases,
            receiver: rule.receiver,
            packing: rule.packing,
            positional_only: rule.positional_only,
            is_async: rule.is_async,
            property: rule.property,
            element: rule.element,
        },
        range: range(&rule.range, m),
        namespace: rule.namespace,
    }
}
