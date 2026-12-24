//! Linked facts: every reference of every file has exactly one outcome.

use scippy_model::{DeclKind, InputLoss, LossReason, ReferenceKind};

use crate::facts::RefKind;
use crate::inventory::{FileId, Inventory};
use crate::outcome::{DefId, Linked};
use crate::parsed::{ParsedFile, ParsedFiles};
use crate::resolver::Resolver;
use crate::span::Span;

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
}

/// A reference, as the encoders read it.
#[derive(Clone, Copy, Debug)]
pub struct ReferenceSite<'f> {
    pub text: &'f str,
    pub span: Span,
    pub kind: ReferenceKind,
}

impl<'a> LinkedFacts<'a> {
    /// Resolve every reference of the parsed files.
    pub fn link(parsed: ParsedFiles<'a>) -> Self {
        let linked = {
            let resolver = Resolver::new(&parsed);
            parsed
                .iter()
                .map(|file| {
                    file.facts()
                        .ref_ids()
                        .map(|reference| {
                            let answer = resolver.resolve_reference(file.id(), reference, 0);
                            Linked {
                                reference,
                                outcome: answer.outcome,
                                route: answer.route,
                            }
                        })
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
            kind: match reference.kind {
                RefKind::Plain | RefKind::ImportName { .. } | RefKind::PathSegment { .. } => {
                    ReferenceKind::Plain
                }
                RefKind::Member | RefKind::Qualified { .. } | RefKind::Own => ReferenceKind::Member,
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
        })
    }

    /// The input that the facts do not cover: files that are not UTF-8, manifests that do not
    /// read, and files with a syntax error.
    pub fn losses(&self) -> &[InputLoss] {
        &self.losses
    }
}
