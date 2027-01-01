//! Linked facts: every reference of every file has exactly one outcome.

use std::collections::{BTreeSet, HashMap};

use scippy_model::{DeclKind, InputLoss, LossReason, ReferenceKind, Role};

use crate::facts::{Def, Reach, RefKind, ScopeId};
use crate::inventory::{FileId, Inventory};
use crate::modules::Implementations;
use crate::native::Native;
use crate::outcome::{DefId, Linked};
use crate::parsed::{ParsedFile, ParsedFiles};
use crate::resolver::Resolver;
use crate::span::Span;
use crate::syntax::BodyDigests;

/// The facts of a project after the link: the parsed files and one outcome for each reference.
pub struct LinkedFacts<'a> {
    parsed: ParsedFiles<'a>,
    linked: Vec<Vec<Linked>>,
    unordered: Vec<DefId>,
    /// The type of each declaration that stands outside the body of its type.
    owners: HashMap<DefId, DefId>,
    implementations: Implementations,
    natives: Vec<Native>,
    losses: Vec<InputLoss>,
}

/// What the resolver answers for a project.
struct Answers {
    /// The outcomes of the references of each file.
    linked: Vec<Vec<Linked>>,
    /// The classes whose bases have no consistent order.
    unordered: Vec<DefId>,
    owners: HashMap<DefId, DefId>,
    implementations: Implementations,
    natives: Vec<Native>,
}

/// A declaration, as the encoders read it.
#[derive(Clone, Copy, Debug)]
pub struct Declaration<'f> {
    pub id: DefId,
    /// The type that the declaration is a member of, when it stands outside the body of the type.
    pub owner: Option<DefId>,
    /// The name of that type as the declaration writes it, also when it names no one type.
    pub member_of: Option<&'f str>,
    pub name: &'f str,
    pub kind: DeclKind,
    pub name_span: Span,
    /// The method of an interface that this method of an extension implements.
    pub implements: Option<DefId>,
    pub extent: Span,
    pub body: Option<Span>,
    /// The span that a summary covers. It is the extent, and for a declaration with decorators it
    /// starts at the first decorator.
    pub summary: Span,
    /// The digests of the declaration. A declaration with a body has them.
    pub digests: Option<&'f BodyDigests>,
}

/// A reference that names a base class in the head of a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaseOf {
    /// The class with the head.
    pub class: DefId,
    /// The place of the base in the head, from 0.
    pub index: u32,
    /// The head writes type arguments after the base, as in `Base[T]`.
    pub arguments: bool,
}

/// A reference, as the encoders read it.
#[derive(Clone, Copy, Debug)]
pub struct ReferenceSite<'f> {
    pub text: &'f str,
    pub span: Span,
    pub kind: ReferenceKind,
    /// `Role::Import` for a name in an import statement, and `Role::Reference` for any other.
    pub role: Role,
    /// The reference names a base class in the head of a class.
    pub base: Option<BaseOf>,
    /// The reference names an interface in the head of an extension: the type of the project
    /// that so implements it.
    pub implementer: Option<DefId>,
}

/// The unit of a file, as the encoders read it.
#[derive(Clone, Copy, Debug)]
pub struct UnitView<'f> {
    /// The files of the unit, in file order. The first one stands for the unit.
    pub files: &'f [FileId],
    /// The name that the file gives the unit.
    pub name: Option<&'f str>,
    /// Where the file gives that name.
    pub name_span: Option<Span>,
    /// The unit is the one of its folder that the path of the folder means.
    pub main: bool,
}

/// The call stack of the thread that resolves the references. The system gives it memory only where
/// the thread uses it.
const LINK_STACK: usize = 512 << 20;
/// How many evaluations may nest on that stack. The budget of an answer ends a chain long before.
/// Only a cycle nests deeper, because a cycle counts as one step.
const LINK_FRAMES: usize = 8192;

/// Resolve every reference on a thread with a deep call stack.
fn answers(parsed: &ParsedFiles<'_>, order: &[FileId], reverse: bool) -> Answers {
    let run = |frames| answers_here(parsed, order, reverse, frames);
    std::thread::scope(|scope| {
        let deep = std::thread::Builder::new()
            .name("scippy-link".to_owned())
            .stack_size(LINK_STACK)
            .spawn_scoped(scope, || run(Some(LINK_FRAMES)));
        match deep {
            Ok(thread) => thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => run(None),
        }
    })
}

fn answers_here(
    parsed: &ParsedFiles<'_>,
    file_order: &[FileId],
    reverse: bool,
    frames: Option<usize>,
) -> Answers {
    let resolver = Resolver::new(parsed);
    if let Some(frames) = frames {
        resolver.queries.set_max_frames(frames);
    }
    let all: Vec<FileId> = parsed.inventory().ids().collect();
    let mut linked: Vec<Option<Vec<Linked>>> = all.iter().map(|_| None).collect();
    for id in file_order.iter().chain(&all) {
        if linked[id.index()].is_some() {
            continue;
        }
        let mut refs: Vec<_> = parsed.get(*id).facts().ref_ids().collect();
        if reverse {
            refs.reverse();
        }
        let mut answers: Vec<Linked> = refs
            .into_iter()
            .map(|reference| {
                let answer = resolver.resolve_reference(*id, reference);
                Linked {
                    reference,
                    outcome: answer.outcome,
                    route: answer.route,
                }
            })
            .collect();
        if reverse {
            answers.reverse();
        }
        linked[id.index()] = Some(answers);
    }
    let classes = all.iter().flat_map(|file| {
        let defs = parsed.get(*file).facts().def_ids();
        defs.map(|local| DefId { file: *file, local })
    });
    Answers {
        linked: linked.into_iter().map(Option::unwrap_or_default).collect(),
        unordered: classes.filter(|c| resolver.has_no_order(*c)).collect(),
        owners: owners(&resolver),
        implementations: resolver.implementations(),
        natives: crate::native::modules(&resolver, parsed.inventory().builds()),
    }
}

/// The first type of each declaration that names its type: two files can declare one type.
fn owners(resolver: &Resolver<'_>) -> HashMap<DefId, DefId> {
    let mut owners = HashMap::new();
    for (class, members) in &resolver.outer.members {
        for member in members.values().flatten() {
            let owner = owners.entry(*member).or_insert(*class);
            *owner = (*owner).min(*class);
        }
    }
    owners
}

impl<'a> LinkedFacts<'a> {
    /// Resolve every reference of the parsed files.
    pub fn link(parsed: ParsedFiles<'a>) -> Self {
        let order: Vec<FileId> = parsed.inventory().ids().collect();
        Self::link_in_order(parsed, &order, false)
    }

    /// Resolve the references in a chosen file and reference order. The outcomes do not depend
    /// on the order: this is the seam that the kernel tests shuffle.
    pub fn link_in_order(
        parsed: ParsedFiles<'a>,
        file_order: &[FileId],
        reverse_refs: bool,
    ) -> Self {
        let Answers {
            linked,
            unordered,
            owners,
            implementations,
            natives,
        } = answers(&parsed, file_order, reverse_refs);
        let mut losses = parsed.inventory().losses().to_vec();
        let broken = parsed.iter().filter(|f| f.facts().has_syntax_error());
        losses.extend(broken.map(|f| {
            InputLoss::at(
                parsed.inventory().file(f.id()).path().clone(),
                LossReason::SyntaxError,
            )
        }));
        Self {
            parsed,
            linked,
            unordered,
            owners,
            implementations,
            natives,
            losses,
        }
    }

    pub fn inventory(&self) -> &'a Inventory {
        self.parsed.inventory()
    }

    pub fn file(&self, id: FileId) -> &ParsedFile {
        self.parsed.get(id)
    }

    /// The outcomes of the references of a file, in the order of the file.
    pub fn references(&self, id: FileId) -> &[Linked] {
        &self.linked[id.index()]
    }

    /// The native modules that the manifests of the project build.
    pub fn natives(&self) -> &[Native] {
        &self.natives
    }

    /// The unit of a file, in a pack with `[unit]`.
    pub fn unit(&self, id: FileId) -> Option<UnitView<'_>> {
        let units = self.parsed.units.as_ref()?;
        let name = self.file(id).facts().unit_name.as_ref();
        Some(UnitView {
            files: units.files(id),
            name: name.map(|(_, name)| name.as_str()),
            name_span: name.map(|(span, _)| *span),
            main: units.is_main(id),
        })
    }

    /// Where a linked reference stands in its file.
    pub fn site(&self, id: FileId, linked: &Linked) -> ReferenceSite<'_> {
        let file = self.file(id);
        let reference = file.facts().reference(linked.reference);
        ReferenceSite {
            text: file.slice(reference.span),
            span: reference.span,
            role: match reference.kind {
                RefKind::ImportName { .. } | RefKind::PathSegment { .. } => Role::Import,
                _ => Role::Reference,
            },
            base: file
                .facts()
                .index
                .bases
                .get(&reference.span)
                .map(|b| BaseOf {
                    class: DefId {
                        file: id,
                        local: b.class,
                    },
                    index: b.index,
                    arguments: b.arguments,
                }),
            implementer: self
                .implementations
                .types
                .get(&(id, reference.span))
                .copied(),
            kind: match reference.kind {
                RefKind::Plain
                | RefKind::ImportName { .. }
                | RefKind::PathSegment { .. }
                | RefKind::Scoped { .. } => ReferenceKind::Plain,
                RefKind::Member | RefKind::Qualified { .. } | RefKind::Field { .. } => {
                    ReferenceKind::Member
                }
                RefKind::Named { .. } => ReferenceKind::Keyword,
            },
        }
    }

    /// The declarations of a file, in the order of their names. Imports are not declarations.
    pub fn declarations(&self, id: FileId) -> impl Iterator<Item = Declaration<'_>> {
        let facts = self.file(id).facts();
        facts
            .def_ids()
            .filter_map(move |local| self.declaration_of(DefId { file: id, local }))
    }

    /// The extents of the nameless function scopes of a file, such as a lambda: a scope that runs
    /// later than the code around it and that no declaration owns. Its names are not visible
    /// outside it. A block whose type a syntax error took is one too.
    pub fn nameless_scopes(&self, id: FileId) -> Vec<Span> {
        let facts = self.file(id).facts();
        let lambdas = facts
            .scopes
            .0
            .iter()
            .filter(|s| s.deferred && !facts.index.by_extent.contains_key(&s.span))
            .map(|s| s.span);
        // A set: two patterns can find one block.
        let all: BTreeSet<Span> = lambdas.chain(facts.nameless.iter().copied()).collect();
        all.into_iter().collect()
    }

    /// The blocks that hold declarations and are no declaration of a container themselves, with a
    /// name for each: the extension of a type, and the body of a variant.
    pub fn named_blocks(&self, id: FileId) -> Vec<(Span, String)> {
        let file = self.file(id);
        let facts = file.facts();
        let text = |span: Span| {
            let words: Vec<&str> = file.slice(span).split_whitespace().collect();
            words.join(" ")
        };
        let extensions = facts.extensions.iter().map(|e| {
            let name = match e.interface {
                Some(interface) => format!("<{} as {}>", text(e.ty), text(interface)),
                None => text(e.named),
            };
            (e.whole, name)
        });
        let variants = facts.defs.iter().filter_map(|d| {
            let body = d.decl()?.body?;
            (d.kind() == Some(DeclKind::Field)).then(|| (body, d.name.clone()))
        });
        extensions.chain(variants).collect()
    }

    /// The local binding that each declaration of a file belongs to, in a pack where a name that
    /// two places bind is not one entity (no `symbols.rebinding`): the place of its first site. A
    /// name that a later one of the same scope hides is another binding. A declaration that code
    /// outside the function can name has none.
    pub fn local_bindings(&self, file: FileId) -> HashMap<DefId, u32> {
        if self.inventory().pack().symbols.rebinding {
            return HashMap::new();
        }
        let facts = self.file(file).facts();
        fn group(def: &Def) -> (&str, ScopeId, u8, Reach) {
            (&def.name, def.scope, def.namespace, def.reach)
        }
        let declared = || {
            let all = facts.def_ids().map(|local| (local, facts.def(local)));
            all.filter(|(_, def)| def.decl().is_some())
        };
        let mut first = HashMap::new();
        for (_, def) in declared() {
            let site = first.entry(group(def)).or_insert(def.name_span.start);
            *site = def.name_span.start.min(*site);
        }
        // Nothing can name a member of a type without a name from outside its file.
        let unnamed = |scope: ScopeId| {
            let class = facts.index.by_extent.get(&facts.scope(scope).span);
            class.is_some_and(|c| facts.def(*c).decl().is_some_and(|d| d.unnamed))
        };
        let enclosed = |def: &Def| {
            facts.scope_chain(def.scope).any(|s| {
                let scope = facts.scope(s);
                scope.hides_locals || scope.deferred || unnamed(s)
            })
        };
        declared()
            .filter(|(_, def)| def.is_local() || enclosed(def))
            .map(|(local, def)| (DefId { file, local }, first[&group(def)]))
            .collect()
    }

    /// The declaration with this id. An import has none.
    pub fn declaration(&self, id: DefId) -> Option<Declaration<'_>> {
        self.declaration_of(id)
    }

    fn declaration_of(&self, id: DefId) -> Option<Declaration<'_>> {
        let def = self.file(id.file).facts().def(id.local);
        let decl = def.decl().filter(|decl| !decl.unnamed)?;
        Some(Declaration {
            id,
            owner: self.owners.get(&id).copied(),
            member_of: def.member_of.map(|at| self.file(id.file).slice(at)),
            name: &def.name,
            kind: decl.kind,
            name_span: def.name_span,
            implements: self.implementations.methods.get(&id).copied(),
            extent: def.extent,
            body: decl.body,
            summary: decl.summary,
            digests: decl.digests.as_ref(),
        })
    }

    /// The classes whose bases have no consistent order, in the order of the files.
    pub fn unordered_classes(&self) -> impl Iterator<Item = Declaration<'_>> {
        self.unordered.iter().filter_map(|id| self.declaration(*id))
    }

    /// The input that the facts do not cover: files that are not UTF-8, manifests that do not
    /// read, and files with a syntax error.
    pub fn losses(&self) -> &[InputLoss] {
        &self.losses
    }
}
