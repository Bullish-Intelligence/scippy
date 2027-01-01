//! The members of classes: declarations in the body of a class, fields that a method sets, and the bases
//! that the class writes. A declaration can also stand outside the body of its class and name it.

use std::collections::{HashMap, HashSet};

use scippy_model::DeclKind;

use crate::facts::{Binding, ScopeId, VALUES};
use crate::inventory::FileId;
use crate::order::{Ancestor, Failure};
use crate::outcome::DefId;
use crate::resolver::Resolver;
use crate::span::Span;
use crate::tables::ClassOrder;
use crate::typing::{Atom, Ty};

/// The members of a class by name.
pub(crate) enum Lookup {
    Found(Vec<DefId>),
    /// A base outside the project, or a declaration whose type is not certain, can hold the
    /// member.
    Poison,
    Missing,
    /// The bases of the class have no consistent order, and the answer needs it. These are the
    /// declarations of the classes of the hierarchy, when two classes or more declare the name,
    /// and none otherwise.
    NoOrder(Vec<DefId>),
    /// The hierarchy is deeper than the engine follows.
    TooDeep,
}

/// The declarations that stand outside the body of their type.
#[derive(Default)]
pub(crate) struct Outer {
    /// Those of each type, by name.
    pub members: HashMap<DefId, HashMap<String, Vec<DefId>>>,
    /// The names of those whose type is not certain, by the unit that declares them. Each can be
    /// a member of any type of its unit.
    unowned: HashSet<(FileId, String)>,
}

impl Outer {
    /// No declaration of the project stands outside the body of its type.
    pub fn is_empty(&self) -> bool {
        self.members.is_empty() && self.unowned.is_empty()
    }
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
    /// Find the type that each declaration outside a body names, once, before the first
    /// reference. The name is read as a written type, so an alias names its type.
    pub(crate) fn collect_outer_members(&self) -> Outer {
        let mut outer = Outer::default();
        for file in self.inventory().ids() {
            let facts = self.facts(file);
            for local in facts.def_ids() {
                let def = facts.def(local);
                let Some(at) = def.member_of else {
                    continue;
                };
                let classes = self.written_classes(file, at);
                if classes.is_empty() {
                    let unit = self.unit_of(file);
                    outer.unowned.insert((unit, def.name.clone()));
                }
                for class in classes {
                    let members = outer.members.entry(class).or_default();
                    let named = members.entry(def.name.clone()).or_default();
                    named.push(Self::id(file, local));
                }
            }
        }
        outer
    }

    /// The declarations of the one type with a body that the written type at `at` names, or none
    /// when that is not certain.
    fn written_classes(&self, file: FileId, at: Span) -> Vec<DefId> {
        self.begin_reference();
        let ty = self.ty_of_annotation(file, at, None);
        let classes: Option<Vec<DefId>> = ty
            .iter()
            .map(|atom| match atom {
                Atom::Inst(class, _) if self.member_scope(*class).is_some() => Some(*class),
                _ => None,
            })
            .collect();
        match classes {
            Some(classes) if !self.limit_hit() && self.entities(&classes).len() == 1 => classes,
            _ => Vec::new(),
        }
    }

    /// A class of the ancestor can have a member of this name that the engine does not see.
    fn may_hide(&self, ancestor: &Ancestor, name: &str) -> bool {
        if let Ancestor::Outside(base) = ancestor {
            return self.outside_can_declare(base, name);
        }
        ancestor.classes().iter().any(|class| {
            let outside = self.merged_classes(*class).1;
            let unowned = !self.outer.unowned.is_empty() && {
                let unit = self.unit_of(class.file());
                self.outer.unowned.contains(&(unit, name.to_owned()))
            };
            unowned || outside.iter().any(|b| self.outside_can_declare(b, name))
        })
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

    /// The members of a type that the name at `member` can denote. A pack with a module tree
    /// finds them in the body of the type and in the blocks that add to it.
    pub fn members_at(
        &self,
        file: FileId,
        member: Span,
        class: DefId,
        args: &[Ty],
        search: Search,
    ) -> Lookup {
        let facts = self.facts(file);
        let Some(reference) = facts.ref_at(member).map(|r| facts.reference(r)) else {
            return Lookup::Missing;
        };
        if self.pack.modules.is_none() {
            return self.class_members(class, &reference.name, search);
        }
        let from = (file, member.start);
        let found = if reference.namespace == VALUES {
            self.method_of(class, args, &reference.name, from)
        } else {
            let entity = self.entity_of(class);
            self.parts_of_type(&entity, &reference.name, reference.namespace, from)
        };
        if found.is_empty() {
            Lookup::Missing
        } else {
            Lookup::Found(found)
        }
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
        for (at, ancestor) in order.iter().enumerate().skip(skip) {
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
                Ancestor::Outside(_) => Vec::new(),
            };
            if !found.is_empty() {
                // Without an optional member, the lookup goes on to the next class.
                let later = &order[at + 1..];
                if found.iter().all(|id| self.is_optional(*id))
                    && later.iter().any(|a| self.can_have(a, name))
                {
                    return Lookup::Poison;
                }
                return Lookup::Found(found);
            }
            if self.may_hide(ancestor, name) {
                return Lookup::Poison;
            }
        }
        Lookup::Missing
    }

    fn can_have(&self, ancestor: &Ancestor, name: &str) -> bool {
        let classes = ancestor.classes();
        let mut own = classes.iter().flat_map(|c| self.own_members(*c, name));
        own.next().is_some() || self.may_hide(ancestor, name)
    }

    /// The members at the smallest depth that declares the name. Several classes of one depth
    /// that declare it all count. A depth with no member of the project can still hold one that
    /// the engine does not see.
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
            if level.iter().any(|a| self.may_hide(a, name)) {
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

    /// A base outside the project can declare the name, unless the pack lists its members and
    /// the name is none of them.
    fn outside_can_declare(&self, base: &str, name: &str) -> bool {
        self.base_members(base)
            .is_none_or(|known| known.iter().any(|m| m == name))
    }

    /// A base outside the project is known to add no members that matter.
    pub(crate) fn adds_no_members(&self, base: &str) -> bool {
        self.base_members(base).is_some_and(<[String]>::is_empty)
    }

    fn base_members(&self, base: &str) -> Option<&[String]> {
        let last = base.rsplit('.').next().unwrap_or("");
        self.pack.types.base_members.get(last).map(Vec::as_slice)
    }

    /// The declarations of `name` in the body of the class, or of a class whose members are its
    /// own, and those outside the body that name the class. A type parameter is no member.
    fn own_members(&self, class: DefId, name: &str) -> Vec<DefId> {
        let mut found = Vec::new();
        for body in self.merged_classes(class).0 {
            let facts = self.facts(body.file());
            let Some(scope) = self.member_scope(body) else {
                continue;
            };
            let declared = facts.declared_in(scope, name).iter().filter(|l| {
                let def = facts.def(**l);
                !def.replaced
                    && def.kind() != Some(DeclKind::TypeParameter)
                    && matches!(def.binding, Binding::Declared(_))
            });
            found.extend(declared.map(|l| Self::id(body.file(), *l)));
        }
        let outer = self.outer.members.get(&class);
        found.extend(outer.and_then(|m| m.get(name)).into_iter().flatten());
        found
    }
}
