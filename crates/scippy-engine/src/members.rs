//! The members of classes: declarations in the body of a class, fields that a method sets, and the bases
//! that the class writes. A declaration can also stand outside the body of its class and name it.

use std::collections::HashMap;

use scippy_model::DeclKind;

use crate::facts::{Binding, ScopeId};
use crate::inventory::FileId;
use crate::order::{Ancestor, Failure};
use crate::outcome::{DefId, Outcome, Target};
use crate::resolver::Resolver;
use crate::tables::ClassOrder;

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

/// The declarations that stand outside the body of their type, by type and name.
pub(crate) type Outer = HashMap<DefId, HashMap<String, Vec<DefId>>>;

/// Where a member search starts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Search {
    /// The class itself, then its bases.
    OwnAndBases,
    /// The bases only, as for a call that names the base classes.
    BasesOnly,
}

impl Resolver<'_> {
    /// Find the type that each declaration outside a body names, once, before the first
    /// reference. The name is looked up as any other name is.
    pub(crate) fn collect_outer_members(&self) -> Outer {
        let mut outer = Outer::new();
        for file in self.inventory().ids() {
            let facts = self.facts(file);
            for local in facts.def_ids() {
                let def = facts.def(local);
                let Some(at) = def.member_of else {
                    continue;
                };
                self.begin_reference();
                let name = self.file(file).slice(at);
                let namespace = facts.ref_at(at).map_or(2, |r| facts.reference(r).namespace);
                let found = self.plain_ns(file, name, at.start, namespace).outcome;
                let Outcome::Resolved(Target::Entity(entity)) = found else {
                    continue;
                };
                for class in entity.sites() {
                    if self.member_scope(*class).is_some() {
                        let members = outer.entry(*class).or_default();
                        let named = members.entry(def.name.clone()).or_default();
                        named.push(Self::id(file, local));
                    }
                }
            }
        }
        outer
    }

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
        self.members_from(class, name, search, &mut Vec::new())
    }

    /// `seen` holds the classes of a choice that the lookup has visited.
    fn members_from(
        &self,
        class: DefId,
        name: &str,
        search: Search,
        seen: &mut Vec<DefId>,
    ) -> Lookup {
        if self.limit_hit() {
            return Lookup::TooDeep;
        }
        if self.pack.types.class_order == ClassOrder::Breadth {
            return self.members_by_level(class, name, search);
        }
        let order = match self.class_order(class) {
            Ok(order) => order,
            Err(Failure::NoOrder) => return self.without_order(class, name, search),
            Err(Failure::TooDeep) => return Lookup::TooDeep,
        };
        let skip = usize::from(search == Search::BasesOnly);
        for ancestor in order.iter().skip(skip) {
            let found = match ancestor {
                Ancestor::Class(c) => self.own_members(*c, name),
                Ancestor::Choice(all) => {
                    let mut found = Vec::new();
                    for one in all {
                        if seen.contains(one) {
                            continue;
                        }
                        seen.push(*one);
                        match self.members_from(*one, name, Search::OwnAndBases, seen) {
                            Lookup::Found(own) => found.extend(own),
                            Lookup::Missing => {}
                            unknown => return unknown,
                        }
                    }
                    found
                }
                Ancestor::Outside(_) => return Lookup::Poison,
            };
            if !found.is_empty() {
                return Lookup::Found(found);
            }
        }
        Lookup::Missing
    }

    /// The members at the smallest depth that declares the name. Several classes of one depth
    /// that declare it all count. A base outside the project at a depth with no member of the
    /// project can hold one.
    fn members_by_level(&self, class: DefId, name: &str, search: Search) -> Lookup {
        let Ok(levels) = self.levels(class) else {
            return Lookup::TooDeep;
        };
        let skip = usize::from(search == Search::BasesOnly);
        for level in levels.iter().skip(skip) {
            let classes = level.iter().flat_map(Ancestor::classes);
            let found: Vec<DefId> = classes.flat_map(|c| self.own_members(*c, name)).collect();
            if !found.is_empty() {
                return Lookup::Found(found);
            }
            if level.iter().any(|a| matches!(a, Ancestor::Outside(_))) {
                return Lookup::Poison;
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
                Ancestor::Choice(_) | Ancestor::Outside(_) => None,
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

    /// The declarations of `name` in the body of the class, and those outside it that name the
    /// class.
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
                def.scope == scope && !def.replaced && matches!(def.binding, Binding::Declared(_))
            })
            .map(|l| Self::id(class.file(), *l))
            .chain(
                self.outer
                    .get(&class)
                    .and_then(|members| members.get(name))
                    .into_iter()
                    .flatten()
                    .copied(),
            )
            .collect()
    }
}
