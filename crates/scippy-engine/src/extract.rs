//! Matches to drafts: run the queries of a pack on a tree and report what each match says.
//!
//! The extractor reads rules and spans. It holds no language knowledge, and it never fails: the
//! load of the pack proved that each pattern has the captures of its rule, and a match that lacks
//! one after a syntax error states nothing.

use std::collections::{BTreeMap, BTreeSet};

use scippy_model::DeclKind;

use crate::assemble::{
    Branch, DefDraft, Drafts, ExportDraft, ImportDraft, ScopeDraft, VisibleRange,
};
use crate::capture::{
    BindsRule, DefinitionRule, ExprRule, MemberRule, RangeRule, Rule, ScopedRule,
};
use crate::facts::{
    ANY, Expr, Extension, FIELDS, Glob, LABELS, Narrow, Pattern, Ref, RefKind, Source, Step, TYPES,
    TypeParam, VALUES, Written,
};
use crate::pack::Pack;
use crate::span::Span;
use crate::syntax::{ImportEnd, Match, Tree};

/// What the queries of `pack` say about a file.
/// `names` are the spans of names that no query finds, such as those in a format string.
pub(crate) fn extract(pack: &Pack, tree: &Tree, text: &str, names: &[Span]) -> Drafts {
    let mut out = Collector::new(pack, tree);
    pack.queries
        .for_each_match(tree, text, 0, |rule, m| out.take(rule, &m, text));
    out.read_embedded(text);
    for name in names {
        out.offer(*name, RefKind::Plain);
    }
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
    /// The arguments, without the elided ones.
    arguments: Vec<Span>,
}

impl Head {
    /// The type without its arguments, when each argument is another parameter of the block.
    fn plain_type(&self, text: &str) -> Option<Span> {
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

    /// Add what a match states. A match that lacks a part which its rule needs states nothing.
    fn take(&mut self, rule: &Rule, m: &Match, text: &str) {
        // `None` says only that a part is missing.
        let _ = self.read(rule, m, text);
    }

    fn read(&mut self, rule: &Rule, m: &Match, text: &str) -> Option<()> {
        match rule {
            Rule::Scope(r) => self.drafts.scopes.push(ScopeDraft {
                span: m.first(r.whole)?,
                inner: r.inner.and_then(|s| m.first(s)),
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
                let mut draft = definition(r, m)?;
                if r.element_by_position {
                    draft.written.element = self.tree.place_among_siblings(draft.name_span);
                }
                if draft.also_reference || draft.redeclares {
                    self.offer(draft.name_span, RefKind::Plain);
                }
                self.drafts.defs.push(draft);
            }
            Rule::Import(r) => {
                let module = m.first(r.module)?;
                self.drafts.imports.push(ImportDraft {
                    name_span: match r.name {
                        Some(name) => m.first(name)?,
                        None => module,
                    },
                    named_by_target: r.name.is_none(),
                    whole: m.first(r.whole)?,
                    module: slice(text, module).to_owned(),
                    item: r.item.and_then(|s| m.first(s)),
                });
            }
            Rule::Glob { module } => self.drafts.globs.push(Glob {
                module: slice(text, m.first(*module)?).to_owned(),
                whole: m.first(*module)?,
                public: false,
            }),
            Rule::ImportTree(slot) => self.import_tree(m.first(*slot)?, text),
            Rule::ModuleFile { name, path } => self.drafts.module_files.push((
                m.first(*name)?,
                path.and_then(|p| m.first(p))
                    .map(|p| slice(text, p).to_owned()),
            )),
            Rule::Extension {
                whole,
                body,
                ty,
                interface,
            } => {
                let (whole, body) = (m.first(*whole)?, m.first(*body)?);
                match m.first(*ty) {
                    Some(ty) => self.drafts.extensions.push(Extension {
                        whole,
                        body,
                        ty,
                        named: ty,
                        interface: interface.and_then(|i| m.first(i)),
                    }),
                    // A block whose type a syntax error took has no container that the file
                    // writes. It is as a scope without a name: nothing outside its file can
                    // name what it holds.
                    None => self.drafts.nameless.push(whole),
                }
            }
            Rule::ExtensionParameter { block, name } => {
                let head = self.heads.entry(m.first(*block)?).or_default();
                head.parameters.push(m.first(*name)?);
            }
            Rule::ExtensionArgument {
                block,
                base,
                argument,
                elided,
            } => {
                let head = self.heads.entry(m.first(*block)?).or_default();
                head.base = Some(m.first(*base)?);
                let argument = m.first(*argument)?;
                if elided.as_deref() != Some(slice(text, argument)) {
                    head.arguments.push(argument);
                }
            }
            Rule::Public(slot) => self.drafts.public.push(m.first(*slot)?),
            Rule::UnitName(slot) => {
                // The name declares nothing and refers to nothing.
                let span = m.first(*slot)?;
                self.drafts.unit_name.get_or_insert(span);
                self.drafts.ignore.push(span);
                self.drafts.undeclared.push(span);
            }
            Rule::Scoped(r) => self.scoped(r, m)?,
            Rule::Plain(slot) => self.offer(m.first(*slot)?, RefKind::Plain),
            Rule::PlainType(slot) => self.offer_ns(m.first(*slot)?, RefKind::Plain, TYPES),
            Rule::PlainAny(slot) => self.offer_ns(m.first(*slot)?, RefKind::Plain, ANY),
            Rule::PlainLabel(slot) => self.offer_ns(m.first(*slot)?, RefKind::Plain, LABELS),
            Rule::Member(r) => self.member(r, m)?,
            Rule::Named { name, callee } => {
                let kind = RefKind::Named {
                    callee: m.first(*callee)?,
                };
                self.offer(m.first(*name)?, kind);
            }
            Rule::Field { name, of } => {
                let kind = RefKind::Field { of: m.first(*of)? };
                self.offer(m.first(*name)?, kind);
            }
            Rule::PathSegment {
                segment,
                module,
                dots,
            } => {
                let (segment, module) = (m.first(*segment)?, m.first(*module)?);
                let dots = dots.and_then(|d| m.first(d)).map_or("", |d| slice(text, d));
                let prefix = format!(
                    "{dots}{}",
                    slice(text, Span::new(module.start as usize, segment.end as usize))
                );
                self.offer(segment, RefKind::PathSegment { prefix, tree: None });
            }
            Rule::Ignore(slot) => self.drafts.ignore.push(m.first(*slot)?),
            Rule::Unbind(slot) => self.drafts.unbind.push(m.first(*slot)?),
            Rule::NoDefinition(slot) => self.drafts.undeclared.push(m.first(*slot)?),
            Rule::Loop(slot) => self.drafts.loops.push(m.first(*slot)?),
            Rule::Choice {
                whole,
                branch,
                default,
            } => self.drafts.branches.push(Branch {
                statement: m.first(*whole)?,
                span: m.first(*branch)?,
                default: *default,
            }),
            Rule::Rebinds(slot) => self.drafts.rebinds.push(m.first(*slot)?),
            Rule::Built(slot) => self.drafts.built.push(m.first(*slot)?),
            Rule::Maybe(slot) => self.drafts.maybe.push(m.first(*slot)?),
            Rule::MacroReach(slot) => self.drafts.macro_reach.push(m.first(*slot)?),
            Rule::Binds(r) => self.binds(r, m, text)?,
            Rule::NoReceiver(slot) => self.drafts.not_receivers.push(m.first(*slot)?),
            Rule::Embedded(slot) => self.embedded.push(m.first(*slot)?),
            Rule::Dotted { whole, segment } => {
                self.paths
                    .entry(m.first(*whole)?)
                    .or_default()
                    .push(m.first(*segment)?);
            }
            Rule::Deferred(slot) => self.drafts.deferred.push(m.first(*slot)?),
            Rule::Literal { whole, class } => {
                self.drafts.literals.insert(m.first(*whole)?, class.clone());
            }
            Rule::Decorated { whole, definition } => self
                .drafts
                .decorated
                .push((m.first(*definition)?, m.first(*whole)?)),
            Rule::Export(r) => self.drafts.exports.push(ExportDraft {
                source: m.first(r.source)?,
                sequence: r.sequence.is_some(),
                element: r.element.and_then(|s| m.first(s)),
                item: r.item.and_then(|s| m.first(s)),
            }),
            Rule::Expr(r) => self.expression(r, m, text)?,
            Rule::Narrow {
                name,
                ty,
                range,
                after,
            } => {
                let whole = m.first(*range)?;
                let range = match after {
                    Some(after) => Span::new(m.first(*after)?.end as usize, whole.end as usize),
                    None => whole,
                };
                self.drafts.narrows.push(Narrow {
                    name: slice(text, m.first(*name)?).to_owned(),
                    ty: m.first(*ty)?,
                    range,
                });
            }
            Rule::TypeParam { name, ty, range } => self.drafts.type_params.push(TypeParam {
                name: slice(text, m.first(*name)?).to_owned(),
                bound: m.first(*ty)?,
                range: m.first(*range)?,
            }),
        }
        Some(())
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

    fn scoped(&mut self, rule: &ScopedRule, m: &Match) -> Option<()> {
        let name = m.first(rule.name)?;
        let scope = rule.scope.and_then(|s| m.first(s));
        if let (Some(whole), Some(head)) = (rule.whole.and_then(|w| m.first(w)), scope) {
            self.drafts
                .exprs
                .insert(whole, Expr::Attr { head, member: name });
        }
        self.offer_ns(name, RefKind::Scoped { scope }, rule.namespace);
        Some(())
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

    /// Every name of a target is a variable. A pack that says how its patterns take a value apart
    /// also gives each name its way from the value.
    fn binds(&mut self, rule: &BindsRule, m: &Match, text: &str) -> Option<()> {
        let targets = self.pack.targets.as_ref()?;
        let names = self.tree.leaves(m.first(rule.target)?, targets);
        let first = |slot: Option<crate::syntax::Slot>| slot.and_then(|s| m.first(s));
        let shaped = !targets.shapes.is_empty();
        let source = first(rule.ty)
            .map(Source::Type)
            .or_else(|| first(rule.value).map(Source::Value));
        let method = first(rule.method);
        for (name, way) in names {
            let constant = slice(text, name).starts_with(char::is_uppercase);
            if targets.uppercase_is_constant && constant {
                continue;
            }
            let mut way = way.filter(|_| shaped && source.is_some());
            if let (Some(steps), Some(member)) = (&mut way, method)
                && let Some(Step::Tuple(index)) = steps.first().copied()
            {
                steps[0] = Step::Closure { member, index };
            }
            if let Some(steps) = &mut way
                && rule.element
            {
                steps.insert(0, Step::Element);
            }
            let pattern = way
                .filter(|steps| !steps.is_empty())
                .zip(source)
                .map(|(steps, source)| Box::new(Pattern { source, steps }));
            // A plain parameter of a closure is a parameter, as its own pattern says.
            let parameter = method.is_some()
                && pattern
                    .as_ref()
                    .is_some_and(|p| matches!(p.steps.as_slice(), [Step::Closure { .. }]));
            if method.is_some() && pattern.is_none() {
                continue;
            }
            self.drafts.defs.push(DefDraft {
                kind: if parameter {
                    DeclKind::Parameter
                } else {
                    DeclKind::Variable
                },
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
                    values: first(rule.value).filter(|_| !shaped).into_iter().collect(),
                    pattern,
                    ..Written::default()
                },
                range: range(&rule.range, m),
                namespace: None,
            });
        }
        Some(())
    }

    fn member(&mut self, rule: &MemberRule, m: &Match) -> Option<()> {
        match rule {
            MemberRule::Bare { name } => self.offer(m.first(*name)?, RefKind::Member),
            MemberRule::Qualified {
                name,
                object,
                whole,
                namespace,
            } => {
                let kind = RefKind::Qualified {
                    object: m.first(*object)?,
                    whole: m.first(*whole)?,
                };
                self.offer_ns(m.first(*name)?, kind, *namespace);
            }
        }
        Some(())
    }

    fn offer(&mut self, span: Span, kind: RefKind) {
        self.offer_ns(span, kind, VALUES);
    }

    fn offer_ns(&mut self, span: Span, kind: RefKind, namespace: u8) {
        // The general pattern takes every name as a value. A pattern that says more wins.
        // A call of a part of a value says more than the name after the dot alone.
        let weight = |kind: &RefKind, namespace: u8| match kind {
            RefKind::Qualified { .. } => (rank(kind), FIELDS - namespace),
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

    fn expression(&mut self, rule: &ExprRule, m: &Match, _text: &str) -> Option<()> {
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
                    head: m.first(*head)?,
                    member: m.first(*member)?,
                },
            ),
            ExprRule::Call { whole, head } => (
                *whole,
                Expr::Call {
                    head: m.first(*head)?,
                },
            ),
            ExprRule::Await { whole, head } => (
                *whole,
                Expr::Await {
                    head: m.first(*head)?,
                },
            ),
            ExprRule::Try { whole, head } => (
                *whole,
                Expr::Try {
                    head: m.first(*head)?,
                },
            ),
            ExprRule::Wrap { whole, head } => (
                *whole,
                Expr::Wrap {
                    head: m.first(*head)?,
                },
            ),
            ExprRule::Slice { whole, head } => (
                *whole,
                Expr::Slice {
                    head: m.first(*head)?,
                },
            ),
            ExprRule::Element { whole, head, key } => (
                *whole,
                Expr::Element {
                    head: m.first(*head)?,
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
                    head: m.first(*head)?,
                    args: args(a),
                },
            ),
            ExprRule::Union { whole, args: a } => (*whole, Expr::Union(args(a))),
            ExprRule::Tuple { whole, args: a } => (*whole, Expr::Tuple(args(a))),
            ExprRule::Str { whole, text: t } => (
                *whole,
                Expr::Str {
                    content: m.first(*t)?,
                },
            ),
            ExprRule::None { whole } => (*whole, Expr::None),
            ExprRule::Cast { whole, head } => (
                *whole,
                Expr::Cast {
                    ty: m.first(*head)?,
                },
            ),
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
            ExprRule::Builtin { .. } => return None,
        };
        let expr = match builtin {
            Some(name) => Expr::Builtin {
                name: m.first(name)?,
                value: Box::new(expr),
            },
            None => expr,
        };
        let at = m.first(whole)?;
        match self.drafts.exprs.get_mut(&at) {
            Some(old) => absorb(old, expr),
            None => {
                self.drafts.exprs.insert(at, expr);
            }
        }
        Some(())
    }

    fn finish(mut self, text: &str) -> Drafts {
        for extension in &mut self.drafts.extensions {
            let head = self.heads.get(&extension.whole);
            if let Some(base) = head.and_then(|h| h.plain_type(text)) {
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

fn definition(rule: &DefinitionRule, m: &Match) -> Option<DefDraft> {
    let first = |slot: Option<crate::syntax::Slot>| slot.and_then(|s| m.first(s));
    let owner = match rule.owner {
        Some(slot) => Some(m.first(slot)?),
        None => None,
    };
    Some(DefDraft {
        kind: rule.kind,
        name_span: m.first(rule.name)?,
        extent: m.first(rule.whole)?,
        body: first(rule.body),
        visible: first(rule.visible),
        owner,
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
            parts: first(rule.part).into_iter().collect(),
            pattern: None,
            enter: first(rule.enter),
            returns: first(rule.returns),
            bases: first(rule.base).into_iter().collect(),
            merged_bases: rule.merged_bases,
            receiver: rule.receiver,
            packing: rule.packing,
            positional_only: rule.positional_only,
            is_async: rule.is_async,
            takes: rule.takes,
            property: rule.property,
            element: rule.element,
        },
        range: range(&rule.range, m),
        namespace: rule.namespace,
    })
}
