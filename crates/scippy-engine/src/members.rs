//! The members of classes: declarations in the body of a class, fields that a method sets, and the bases
//! that the class writes.

use scippy_model::DeclKind;

use crate::facts::{Binding, Expr, ScopeId};
use crate::inventory::FileId;
use crate::outcome::DefId;
use crate::resolver::Resolver;
use crate::span::Span;
use crate::typing::Atom;

/// How deep the search climbs through bases.
const MAX_BASE_DEPTH: u32 = 12;

/// The members of a class by name.
pub(crate) enum Lookup {
    Found(Vec<DefId>),
    /// A base outside the project can hold the member.
    Poison,
    Missing,
}

/// Where a member search starts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Search {
    /// The class itself, then its bases.
    OwnAndBases,
    /// The bases only, as for a call that names the base classes.
    BasesOnly,
}

impl Resolver<'_> {
    pub fn is_callable(&self, id: DefId) -> bool {
        self.def(id).kind() == Some(DeclKind::Function)
    }

    /// The scope that holds the members of a declaration, when it is a type that has a body.
    pub fn member_scope(&self, id: DefId) -> Option<ScopeId> {
        let def = self.def(id);
        match def.kind()? {
            DeclKind::Function
            | DeclKind::Variable
            | DeclKind::Parameter
            | DeclKind::Field
            | DeclKind::TypeParameter => None,
            _ => self.facts(id.file()).scope_of_extent(def.extent),
        }
    }

    /// The class that a scope with members belongs to.
    pub fn class_of_scope(&self, file: FileId, scope: ScopeId) -> Option<DefId> {
        let facts = self.facts(file);
        let local = *facts.index.by_extent.get(&facts.scope(scope).span)?;
        (facts.def(local).kind() == Some(DeclKind::Class)).then(|| Self::id(file, local))
    }

    /// The class that holds the code at `pos`, if any.
    pub fn class_at(&self, file: FileId, pos: u32) -> Option<DefId> {
        let facts = self.facts(file);
        let scope = facts
            .scope_chain(facts.scope_at(pos))
            .find(|s| facts.scope(*s).members)?;
        self.class_of_scope(file, scope)
    }

    pub fn class_members(&self, class: DefId, name: &str, search: Search, depth: u32) -> Lookup {
        if depth > MAX_BASE_DEPTH {
            return Lookup::Poison;
        }
        if search == Search::OwnAndBases {
            let own = self.own_members(class, name);
            if !own.is_empty() {
                return Lookup::Found(own);
            }
        }
        let bases = self
            .def(class)
            .written()
            .map(|w| w.bases.clone())
            .unwrap_or_default();
        for base in bases {
            match self.through_base(class.file(), base, name, depth) {
                Lookup::Missing => {}
                other => return other,
            }
        }
        Lookup::Missing
    }

    /// The declarations of `name` in the body of the class.
    fn own_members(&self, class: DefId, name: &str) -> Vec<DefId> {
        let facts = self.facts(class.file());
        let Some(scope) = self.member_scope(class) else {
            return Vec::new();
        };
        facts
            .defs_named(name)
            .iter()
            .filter(|l| {
                let def = facts.def(**l);
                def.scope == scope && matches!(def.binding, Binding::Declared(_))
            })
            .map(|l| Self::id(class.file(), *l))
            .collect()
    }

    fn through_base(&self, file: FileId, base: Span, name: &str, depth: u32) -> Lookup {
        let head = self.base_head(file, base);
        let ty = self.ty_of_expr(file, head, depth + 1);
        if let [Atom::Class(base_class)] = ty.as_slice() {
            return self.class_members(*base_class, name, Search::OwnAndBases, depth + 1);
        }
        // A base that is not a class of the project is fine when it is known to add nothing.
        let last = self.text(file, head).rsplit('.').next().unwrap_or("");
        if self.pack.types.ignore_bases.iter().any(|b| b == last) {
            Lookup::Missing
        } else {
            Lookup::Poison
        }
    }

    /// `Base[int]` names the class `Base`.
    fn base_head(&self, file: FileId, base: Span) -> Span {
        match self.facts(file).exprs.get(&base) {
            Some(Expr::Index { head, .. }) => *head,
            _ => base,
        }
    }
}
