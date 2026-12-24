//! The outcome of each kind of reference.

use scippy_model::{Candidates, DeclKind};

use crate::facts::{LocalDef, RefIndex, RefKind};
use crate::inventory::FileId;
use crate::members::{Lookup, Search};
use crate::outcome::{DefId, Entity, Outcome, Reason, Route, Target};
use crate::paths::Located;
use crate::resolver::{Answer, Resolver};
use crate::span::Span;
use crate::typing::{Atom, MAX_TYPE_DEPTH, Ty};

/// Whether every base class of a class belongs to the project.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Chain {
    Known,
    /// A base class outside the project can add members.
    Open,
}

impl Resolver<'_> {
    /// The one outcome of a reference.
    pub fn resolve_reference(&self, file: FileId, reference: RefIndex, depth: u32) -> Answer {
        if depth > MAX_TYPE_DEPTH {
            return Answer::unresolved(Reason::TooDeep);
        }
        let facts = self.facts(file);
        let r = facts.reference(reference);
        let name = self.text(file, r.span);
        match &r.kind {
            RefKind::Plain => self.plain(file, name, r.span.start, depth),
            RefKind::Member => Answer::unresolved(Reason::NoObject),
            RefKind::PathSegment { prefix } => self.path_segment(file, prefix),
            RefKind::Named { callee } => self.keyword(file, name, *callee, depth),
            RefKind::ImportName { binding } => self.import_name(file, *binding, depth),
            RefKind::Qualified { object, .. } => {
                let object_ty = self.ty_of_expr(file, *object, depth + 1);
                self.member_of(&object_ty, name, depth)
            }
            RefKind::Own => self.own_member(file, name, r.span, depth),
        }
    }

    fn path_segment(&self, file: FileId, prefix: &str) -> Answer {
        match self.locate(file, prefix) {
            Located::File(unit) => Answer::target(Target::Module(unit), Route::Segment),
            Located::External => Answer::unresolved(Reason::ExternalModule),
            Located::Missing => Answer::unresolved(Reason::ModuleNotFound),
        }
    }

    fn import_name(&self, file: FileId, binding: LocalDef, depth: u32) -> Answer {
        match self.follow(Self::id(file, binding), depth) {
            Outcome::Resolved(Target::Module(unit)) => {
                Answer::target(Target::Module(unit), Route::Module)
            }
            other => Answer::new(other, Route::Import),
        }
    }

    /// The declarations that a member name denotes on the type of its object.
    fn member_of(&self, object: &Ty, name: &str, depth: u32) -> Answer {
        if let [Atom::Module(unit)] = object.as_slice() {
            return self.module_member(*unit, name);
        }
        if object.is_empty() || object.iter().any(|a| matches!(a, Atom::Unknown)) {
            return Answer::unresolved(Reason::ReceiverUnknown);
        }
        let mut groups: Vec<Entity> = Vec::new();
        for atom in object {
            match atom {
                Atom::Inst(class, _) | Atom::Class(class) | Atom::Super(class) => {
                    let search = if matches!(atom, Atom::Super(_)) {
                        Search::BasesOnly
                    } else {
                        Search::OwnAndBases
                    };
                    match self.class_members(*class, name, search, depth) {
                        Lookup::Found(sites) => groups.extend(Entity::new(sites)),
                        Lookup::Poison => {
                            return Answer::unresolved(Reason::MemberMayBeInExternalBase);
                        }
                        Lookup::Missing => {}
                    }
                }
                Atom::Module(_) => return Answer::unresolved(Reason::ModuleInUnion),
                Atom::Func(..) | Atom::Ext(..) | Atom::None | Atom::Unknown => {}
            }
        }
        self.typed(groups, Reason::MemberNotFound, Route::Typed)
    }

    fn module_member(&self, unit: FileId, name: &str) -> Answer {
        match self.top_member(unit, name, 0) {
            Outcome::Unresolved(_) => self.child_module(unit, name).map_or_else(
                || Answer::unresolved(Reason::NameNotInModule),
                |child| Answer::target(Target::Module(child), Route::Module),
            ),
            found => Answer::new(found, Route::Module),
        }
    }

    /// The entities of a lookup: none, one, or several that the code does not choose between.
    fn typed(&self, mut groups: Vec<Entity>, none: Reason, route: Route) -> Answer {
        groups.sort();
        groups.dedup();
        let outcome = match groups.len() {
            0 => return Answer::unresolved(none),
            1 => Outcome::Resolved(Target::Entity(groups.remove(0))),
            _ => match Candidates::new(groups) {
                Ok(candidates) => Outcome::Ambiguous(candidates),
                Err(_) => return Answer::unresolved(none),
            },
        };
        Answer::new(outcome, route)
    }

    /// A named argument: the parameter of that name in what the call calls.
    fn keyword(&self, file: FileId, name: &str, callee: Span, depth: u32) -> Answer {
        let mut groups: Vec<Entity> = Vec::new();
        for atom in self.ty_of_expr(file, callee, depth + 1) {
            match atom {
                Atom::Func(func, _) => groups.extend(self.parameters_named(func, name)),
                Atom::Class(class) => groups.extend(self.class_keyword(class, name, depth)),
                _ => {}
            }
        }
        self.typed(groups, Reason::KeywordNotAParameter, Route::Keyword)
    }

    fn parameters_named(&self, func: DefId, name: &str) -> Option<Entity> {
        let facts = self.facts(func.file());
        let scope = facts.scope_of_extent(self.def(func).extent)?;
        let sites = facts
            .defs_named(name)
            .iter()
            .filter(|l| {
                let def = facts.def(**l);
                def.scope == scope && def.kind() == Some(DeclKind::Parameter)
            })
            .map(|l| Self::id(func.file(), *l))
            .collect();
        Entity::new(sites)
    }

    /// The keywords of a call of a class name the parameters of its constructor. A class with
    /// no constructor in a known chain takes keywords for its fields.
    fn class_keyword(&self, class: DefId, name: &str, depth: u32) -> Vec<Entity> {
        let Some(constructor) = self.pack.types.constructor.as_deref() else {
            return Vec::new();
        };
        match self.class_members(class, constructor, Search::OwnAndBases, depth + 1) {
            Lookup::Found(found) => found
                .into_iter()
                .filter(|c| self.is_callable(*c))
                .filter_map(|c| self.parameters_named(c, name))
                .collect(),
            Lookup::Missing => self.fields_named(class, name, Chain::Known, depth),
            Lookup::Poison => self.fields_named(class, name, Chain::Open, depth),
        }
    }

    /// Fields that a keyword can name. Behind an external base, only a written field counts.
    fn fields_named(&self, class: DefId, name: &str, chain: Chain, depth: u32) -> Vec<Entity> {
        let Lookup::Found(found) = self.class_members(class, name, Search::OwnAndBases, depth + 1)
        else {
            return Vec::new();
        };
        let fields: Vec<DefId> = found
            .into_iter()
            .filter(|d| {
                let def = self.def(*d);
                let is_field = matches!(def.kind(), Some(DeclKind::Variable | DeclKind::Field));
                is_field && (chain == Chain::Known || def.written().is_some_and(|w| w.ty.is_some()))
            })
            .collect();
        Entity::new(fields).into_iter().collect()
    }

    /// A member of the class that holds the code, named through the value that holds the instance.
    fn own_member(&self, file: FileId, name: &str, at: Span, depth: u32) -> Answer {
        let facts = self.facts(file);
        let holder = facts
            .scope_chain(facts.scope_at(at.start))
            .find(|s| facts.scope(*s).members);
        let Some(scope) = holder else {
            return Answer::unresolved(Reason::OwnMemberOutsideClass);
        };
        let own: Vec<DefId> = facts
            .defs_named(name)
            .iter()
            .filter(|l| {
                let def = facts.def(**l);
                def.scope == scope && def.decl().is_some()
            })
            .map(|l| Self::id(file, *l))
            .collect();
        if !own.is_empty() {
            return Answer::sites(own, Route::OwnMember);
        }
        let Some(class) = self.class_of_scope(file, scope) else {
            return Answer::unresolved(Reason::OwnMemberNotFound);
        };
        match self.class_members(class, name, Search::BasesOnly, depth + 1) {
            Lookup::Found(sites) => Answer::sites(sites, Route::Typed),
            Lookup::Poison => Answer::unresolved(Reason::OwnMemberMayBeInExternalBase),
            Lookup::Missing => Answer::unresolved(Reason::OwnMemberNotFound),
        }
    }
}
