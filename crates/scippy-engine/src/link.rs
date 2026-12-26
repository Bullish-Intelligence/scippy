//! Linked facts: every reference of every file has exactly one outcome.

use scippy_model::{DeclKind, InputLoss, LossReason, ReferenceKind, Role};

use crate::facts::RefKind;
use crate::inventory::{FileId, Inventory};
use crate::outcome::{DefId, Linked};
use crate::parsed::{ParsedFile, ParsedFiles};
use crate::resolver::Resolver;
use crate::span::Span;
use crate::syntax::BodyDigests;

/// The facts of a project after the link: the parsed files and one outcome for each reference.
pub struct LinkedFacts<'a> {
    parsed: ParsedFiles<'a>,
    linked: Vec<Vec<Linked>>,
    losses: Vec<InputLoss>,
}

/// A declaration, as the encoders read it.
#[derive(Clone, Copy, Debug)]
pub struct Declaration<'f> {
    pub id: DefId,
    pub name: &'f str,
    pub kind: DeclKind,
    pub name_span: Span,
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
        let linked = {
            let resolver = Resolver::new(&parsed);
            let mut settled: std::collections::HashMap<(FileId, crate::facts::RefIndex), Linked> =
                std::collections::HashMap::new();
            let all: Vec<FileId> = parsed.inventory().ids().collect();
            let mut order = file_order.to_vec();
            for id in &all {
                if !order.contains(id) {
                    order.push(*id);
                }
            }
            for id in order {
                let file = parsed.get(id);
                let mut refs: Vec<_> = file.facts().ref_ids().collect();
                if reverse_refs {
                    refs.reverse();
                }
                for reference in refs {
                    let answer = resolver.resolve_reference(id, reference);
                    settled.insert(
                        (id, reference),
                        Linked {
                            reference,
                            outcome: answer.outcome,
                            route: answer.route,
                        },
                    );
                }
            }
            all.iter()
                .map(|id| {
                    let file = parsed.get(*id);
                    file.facts()
                        .ref_ids()
                        .map(|reference| settled.remove(&(*id, reference)).expect("settled"))
                        .collect()
                })
                .collect()
        };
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
            kind: match reference.kind {
                RefKind::Plain
                | RefKind::ImportName { .. }
                | RefKind::PathSegment { .. }
                | RefKind::Scoped { .. } => ReferenceKind::Plain,
                RefKind::Member | RefKind::Qualified { .. } => ReferenceKind::Member,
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
    /// outside it.
    pub fn nameless_scopes(&self, id: FileId) -> Vec<Span> {
        let facts = self.file(id).facts();
        facts
            .scopes
            .0
            .iter()
            .filter(|s| s.deferred && !facts.index.by_extent.contains_key(&s.span))
            .map(|s| s.span)
            .collect()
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
            let ty = text(e.ty);
            let name = match e.interface {
                Some(interface) => format!("<{ty} as {}>", text(interface)),
                None => ty,
            };
            (e.whole, name)
        });
        let variants = facts.defs.iter().filter_map(|d| {
            let body = d.decl()?.body?;
            (d.kind() == Some(DeclKind::Field)).then(|| (body, d.name.clone()))
        });
        extensions.chain(variants).collect()
    }

    /// The local binding that the declaration belongs to, in a pack with a module tree: the place
    /// of its first site. A name that a later one of the same scope hides is another binding.
    /// `None` for a declaration that code outside the function can name.
    pub fn local_binding(&self, id: DefId) -> Option<u32> {
        self.inventory().pack().modules.as_ref()?;
        let facts = self.file(id.file).facts();
        let def = facts.def(id.local);
        let in_function = facts
            .scope_chain(def.scope)
            .any(|s| facts.scope(s).hides_locals || facts.scope(s).deferred);
        if !def.is_local() && !in_function {
            return None;
        }
        let same = |other: &&crate::facts::Def| {
            other.scope == def.scope
                && other.namespace == def.namespace
                && other.reach == def.reach
                && other.decl().is_some()
        };
        let sites = facts.defs_named(&def.name).iter().map(|l| facts.def(*l));
        sites.filter(same).map(|d| d.name_span.start).min()
    }

    /// The declaration with this id. An import has none.
    pub fn declaration(&self, id: DefId) -> Option<Declaration<'_>> {
        self.declaration_of(id)
    }

    fn declaration_of(&self, id: DefId) -> Option<Declaration<'_>> {
        let def = self.file(id.file).facts().def(id.local);
        let decl = def.decl()?;
        Some(Declaration {
            id,
            name: &def.name,
            kind: decl.kind,
            name_span: def.name_span,
            extent: def.extent,
            body: decl.body,
            summary: decl.summary,
            digests: decl.digests.as_ref(),
        })
    }

    /// The input that the facts do not cover: files that are not UTF-8, manifests that do not
    /// read, and files with a syntax error.
    pub fn losses(&self) -> &[InputLoss] {
        &self.losses
    }
}
