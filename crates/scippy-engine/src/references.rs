//! The outcome of each kind of reference.

use scippy_model::DeclKind;

use crate::capture::Packing;
use crate::facts::{LocalDef, RefIndex, RefKind};
use crate::inventory::FileId;
use crate::members::{Lookup, Search};
use crate::outcome::{DefId, Entity, Outcome, Reason, Route, Target};
use crate::paths::Located;
use crate::resolver::{Answer, Resolver};
use crate::span::Span;
use crate::typing::{Atom, MAX_TYPE_DEPTH, Ty};

/// What a function does with a keyword argument.
enum Parameter {
    Named(Entity),
    /// A parameter that collects the extra keyword arguments takes it.
    Collected,
    Absent,
}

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
            RefKind::Plain => self.plain(file, name, r.span.start),
            RefKind::Member => Answer::unresolved(Reason::NoObject),
            RefKind::PathSegment { prefix } => self.path_segment(file, prefix),
            RefKind::Named { callee } => self.keyword(file, name, *callee, depth),
            RefKind::ImportName { binding } => self.import_name(file, *binding),
            RefKind::Qualified { object, .. } => {
                let object_ty = self.ty_of_expr(file, *object, depth + 1);
                self.member_of(&object_ty, name, depth)
            }
        }
    }

    fn path_segment(&self, file: FileId, prefix: &str) -> Answer {
        match self.locate(file, prefix) {
            Located::File(unit) => Answer::target(Target::Module(unit), Route::Segment),
            Located::External => Answer::unresolved(Reason::ExternalModule),
            Located::Folder(_) => Answer::unresolved(Reason::NamespaceFolder),
            Located::Missing => Answer::unresolved(Reason::ModuleNotFound),
        }
    }

    fn import_name(&self, file: FileId, binding: LocalDef) -> Answer {
        match self.follow(Self::id(file, binding)) {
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
        if object.contains(&Atom::TooDeep) {
            return Answer::unresolved(Reason::TooDeep);
        }
        if object.is_empty() || object.contains(&Atom::Unknown) {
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
                        Lookup::Found(sites) => groups.extend(self.entities(&sites)),
                        Lookup::Poison => {
                            return Answer::unresolved(Reason::MemberMayBeInExternalBase);
                        }
                        Lookup::NoOrder => return Answer::unresolved(Reason::NoClassOrder),
                        Lookup::TooDeep => return Answer::unresolved(Reason::TooDeep),
                        Lookup::Missing => {}
                    }
                }
                Atom::Module(_) => return Answer::unresolved(Reason::ModuleInUnion),
                Atom::Func(..) | Atom::Ext(..) | Atom::None | Atom::Unknown | Atom::TooDeep => {}
            }
        }
        self.answer_of(groups, Reason::MemberNotFound, Route::Typed)
    }

    fn module_member(&self, unit: FileId, name: &str) -> Answer {
        match self.top_member(unit, name) {
            Outcome::Unresolved(Reason::NameNotInModule) => {
                self.child_module(unit, name).map_or_else(
                    || Answer::unresolved(Reason::NameNotInModule),
                    |child| Answer::target(Target::Module(child), Route::Module),
                )
            }
            found => Answer::new(found, Route::Module),
        }
    }

    /// A named argument: the parameter of that name in what the call calls.
    fn keyword(&self, file: FileId, name: &str, callee: Span, depth: u32) -> Answer {
        let mut groups: Vec<Entity> = Vec::new();
        let mut limit = None;
        let callee_ty = self.ty_of_expr(file, callee, depth + 1);
        let known = !callee_ty.is_empty()
            && callee_ty
                .iter()
                .all(|a| matches!(a, Atom::Func(..) | Atom::Class(_)));
        for atom in callee_ty {
            match atom {
                Atom::Func(func, _) => match self.parameter_named(func, name) {
                    Parameter::Named(entity) => groups.push(entity),
                    Parameter::Collected => limit = Some(Reason::KeywordCollected),
                    Parameter::Absent => {}
                },
                Atom::Class(class) => match self.class_keyword(class, name, depth) {
                    Ok(found) => groups.extend(found),
                    Err(reason) => limit = Some(reason),
                },
                Atom::TooDeep => limit = Some(Reason::TooDeep),
                _ => {}
            }
        }
        match limit {
            Some(reason) if groups.is_empty() => Answer::unresolved(reason),
            _ => {
                let none = if known {
                    Reason::KeywordNotAParameter
                } else {
                    Reason::CalleeUnknown
                };
                self.answer_of(groups, none, Route::Keyword)
            }
        }
    }

    /// What a function does with the keyword `name`: a parameter of that name takes it, or a
    /// parameter that collects keywords does. A parameter never takes a keyword by the name that
    /// it collects the other keywords under.
    fn parameter_named(&self, func: DefId, name: &str) -> Parameter {
        let facts = self.facts(func.file());
        let Some(scope) = facts.scope_of_extent(self.def(func).extent) else {
            return Parameter::Absent;
        };
        let params = facts
            .index
            .parameters
            .get(&scope)
            .map_or(&[][..], Vec::as_slice);
        let packing = |l: &LocalDef| facts.def(*l).written().and_then(|w| w.packing);
        let takes_keywords = |def: &crate::facts::Def| {
            def.written()
                .is_some_and(|w| w.packing.is_none() && !w.positional_only)
        };
        let named: Vec<DefId> = params
            .iter()
            .filter(|l| facts.def(**l).name == name && takes_keywords(facts.def(**l)))
            .map(|l| Self::id(func.file(), *l))
            .collect();
        if let Some(entity) = self.entities(&named).into_iter().next() {
            Parameter::Named(entity)
        } else if params.iter().any(|l| packing(l) == Some(Packing::Keyword)) {
            Parameter::Collected
        } else {
            Parameter::Absent
        }
    }

    /// The keywords of a call of a class name the parameters of its constructor. A class with
    /// no constructor in a known chain takes keywords for its fields.
    fn class_keyword(&self, class: DefId, name: &str, depth: u32) -> Result<Vec<Entity>, Reason> {
        let Some(constructor) = self.pack.types.constructor.as_deref() else {
            return Ok(Vec::new());
        };
        match self.class_members(class, constructor, Search::OwnAndBases, depth + 1) {
            Lookup::Found(found) => self.constructor_keyword(&found, name),
            Lookup::Missing => self.fields_named(class, name, Chain::Known, depth),
            Lookup::Poison => match self.fields_named(class, name, Chain::Open, depth)? {
                fields if fields.is_empty() => Err(Reason::CalleeUnknown),
                fields => Ok(fields),
            },
            Lookup::NoOrder => Err(Reason::NoClassOrder),
            Lookup::TooDeep => Err(Reason::TooDeep),
        }
    }

    /// The parameters that the constructors of a class give to the keyword.
    fn constructor_keyword(
        &self,
        constructors: &[DefId],
        name: &str,
    ) -> Result<Vec<Entity>, Reason> {
        let mut named = Vec::new();
        let mut collected = false;
        for constructor in constructors.iter().filter(|c| self.is_callable(**c)) {
            match self.parameter_named(*constructor, name) {
                Parameter::Named(entity) => named.push(entity),
                Parameter::Collected => collected = true,
                Parameter::Absent => {}
            }
        }
        if named.is_empty() && collected {
            Err(Reason::KeywordCollected)
        } else {
            Ok(named)
        }
    }

    /// Fields that a keyword can name. Behind an external base, only a written field counts.
    fn fields_named(
        &self,
        class: DefId,
        name: &str,
        chain: Chain,
        depth: u32,
    ) -> Result<Vec<Entity>, Reason> {
        let found = match self.class_members(class, name, Search::OwnAndBases, depth + 1) {
            Lookup::Found(found) => found,
            Lookup::TooDeep => return Err(Reason::TooDeep),
            Lookup::NoOrder => return Err(Reason::NoClassOrder),
            Lookup::Poison | Lookup::Missing => return Ok(Vec::new()),
        };
        let fields: Vec<DefId> = found
            .into_iter()
            .filter(|d| {
                let def = self.def(*d);
                let is_field = matches!(def.kind(), Some(DeclKind::Variable | DeclKind::Field));
                is_field && (chain == Chain::Known || def.written().is_some_and(|w| w.ty.is_some()))
            })
            .collect();
        Ok(self.entities(&fields))
    }
}
