//! The members of classes: declarations in the body of a class, fields that a method sets, and the bases
//! that the class writes.

use scippy_model::DeclKind;

use crate::facts::{Binding, ScopeId};
use crate::inventory::FileId;
use crate::order::{Ancestor, Failure};
use crate::outcome::DefId;
use crate::resolver::Resolver;

/// The members of a class by name.
pub(crate) enum Lookup {
    Found(Vec<DefId>),
    /// A base outside the project can hold the member.
    Poison,
    Missing,
    /// The bases of the class have no consistent order, and the answer needs it. These are the
    /// declarations of the classes of the hierarchy, when two classes or more declare the name,
    /// and none otherwise.
    NoOrder(Vec<DefId>),
    /// The hierarchy is deeper than the engine follows.
    TooDeep,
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

    /// The members called `name` of a class: the first class in the order that declares one.
    pub fn class_members(&self, class: DefId, name: &str, search: Search) -> Lookup {
        if self.limit_hit() {
            return Lookup::TooDeep;
        }
        let order = match self.class_order(class) {
            Ok(order) => order,
            Err(Failure::NoOrder) => return self.without_order(class, name, search),
            Err(Failure::TooDeep) => return Lookup::TooDeep,
        };
        let skip = usize::from(search == Search::BasesOnly);
        // A declaration that extends an earlier one of its class has that one for a base.
        if skip == 1 {
            match self.extended(class) {
                Ok(Some(earlier)) => {
                    let own = self.own_members(earlier, name);
                    if !own.is_empty() {
                        return Lookup::Found(own);
                    }
                }
                Ok(None) => {}
                Err(_) => return Lookup::TooDeep,
            }
        }
        for ancestor in order.iter().skip(skip) {
            match ancestor {
                Ancestor::Class(c) => {
                    let own = self.own_members(*c, name);
                    if !own.is_empty() {
                        return Lookup::Found(own);
                    }
                }
                Ancestor::Outside(_) => return Lookup::Poison,
            }
        }
        Lookup::Missing
    }

    /// The class itself comes first in any order. Behind it, the classes that declare the name
    /// compete.
    fn without_order(&self, class: DefId, name: &str, search: Search) -> Lookup {
        if search == Search::OwnAndBases {
            let own = self.own_members(class, name);
            if !own.is_empty() {
                return Lookup::Found(own);
            }
        }
        let Ok(hierarchy) = self.depth_first(class) else {
            return Lookup::TooDeep;
        };
        let declared: Vec<Vec<DefId>> = hierarchy
            .iter()
            .skip(1)
            .filter_map(|ancestor| match ancestor {
                Ancestor::Class(c) => Some(self.own_members(*c, name)),
                Ancestor::Outside(_) => None,
            })
            .filter(|own| !own.is_empty())
            .collect();
        let competing = if declared.len() > 1 {
            declared.concat()
        } else {
            Vec::new()
        };
        Lookup::NoOrder(competing)
    }

    /// A base outside the project is known to add no members that matter.
    pub(crate) fn adds_no_members(&self, text: &str) -> bool {
        let last = text.rsplit('.').next().unwrap_or("");
        self.pack.types.ignore_bases.iter().any(|b| b == last)
    }

    /// The declarations of a class. One name that a scope declares as a class several times, such
    /// as in two branches, is one class.
    pub(crate) fn class_declarations(&self, class: DefId) -> Vec<DefId> {
        let facts = self.facts(class.file());
        let def = facts.def(class.local());
        facts
            .defs_named(&def.name)
            .iter()
            .filter(|l| {
                let other = facts.def(**l);
                **l == class.local()
                    || other.scope == def.scope
                        && other.kind() == Some(DeclKind::Class)
                        && other.lasts(facts.scope(def.scope))
            })
            .map(|l| Self::id(class.file(), *l))
            .collect()
    }

    /// The declaration that gives the bases of a class where code names the class: the first one
    /// that writes a base, or else the first one.
    pub(crate) fn class_of_name(&self, class: DefId) -> DefId {
        let all = self.class_declarations(class);
        let based = all
            .iter()
            .find(|d| self.def(**d).written().is_some_and(|w| !w.bases.is_empty()));
        *based.unwrap_or(&all[0])
    }

    /// The members called `name` of one class: those of this declaration, or else those of all
    /// its declarations.
    fn own_members(&self, class: DefId, name: &str) -> Vec<DefId> {
        let own = self.members_in(class, name);
        if !own.is_empty() {
            return own;
        }
        let all = self.class_declarations(class);
        all.into_iter()
            .flat_map(|d| self.members_in(d, name))
            .collect()
    }

    /// The declarations of `name` in the body of one declaration of a class.
    fn members_in(&self, class: DefId, name: &str) -> Vec<DefId> {
        let facts = self.facts(class.file());
        let Some(scope) = self.member_scope(class) else {
            return Vec::new();
        };
        facts
            .defs_named(name)
            .iter()
            .filter(|l| {
                let def = facts.def(**l);
                def.scope == scope
                    && def.lasts(facts.scope(scope))
                    && matches!(def.binding, Binding::Declared(_))
            })
            .map(|l| Self::id(class.file(), *l))
            .collect()
    }
}
