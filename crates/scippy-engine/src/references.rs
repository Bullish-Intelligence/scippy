//! The outcome of each kind of reference.

use scippy_model::DeclKind;

use crate::capture::Packing;
use crate::facts::{LocalDef, RefIndex, RefKind};
use crate::inventory::FileId;
use crate::members::{Lookup, Search};
use crate::outcome::{DefId, Entity, Outcome, Outside, Reason, Route, Target};
use crate::paths::Located;
use crate::resolver::{Answer, Resolver};
use crate::span::Span;
use crate::typing::{Atom, Ty};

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
    /// The one outcome of a reference. The budget is fresh for one top-level reference.
    pub fn resolve_reference(&self, file: FileId, reference: RefIndex) -> Answer {
        self.begin_reference();
        let answer = self.resolve_reference_inner(file, reference);
        if self.limit_hit() {
            Answer::unresolved(Reason::TooDeep)
        } else {
            answer
        }
    }

    pub(crate) fn resolve_reference_inner(&self, file: FileId, reference: RefIndex) -> Answer {
        if self.limit_hit() {
            return Answer::unresolved(Reason::TooDeep);
        }
        if self.pack.modules.is_some() {
            return self.in_modules(file, reference);
        }
        let facts = self.facts(file);
        let r = facts.reference(reference);
        let name = r.name.as_str();
        match &r.kind {
            RefKind::Plain => self.plain_ns(file, name, r.span.start, r.namespace),
            RefKind::Member | RefKind::Scoped { .. } => Answer::unresolved(Reason::NoObject),
            RefKind::PathSegment { prefix, .. } => self.path_segment(file, prefix),
            RefKind::Named { callee } => self.keyword(file, name, *callee),
            RefKind::Field { of } => {
                let ty = self.ty_of_annotation(file, *of, None);
                self.field_or_plain(file, &ty, reference)
            }
            RefKind::ImportName { binding } => self.import_name(file, *binding, r.namespace),
            RefKind::Qualified { object, .. } => {
                let object_ty = self.ty_of_expr(file, *object);
                self.member_of(file, &object_ty, r.span)
            }
        }
    }

    /// A field of a written type. Only a field counts: a method of the name is not what a key
    /// names. When the type surely has no such field, such as a container that takes any value as
    /// a key, the name is a plain name.
    fn field_or_plain(&self, file: FileId, ty: &Ty, reference: RefIndex) -> Answer {
        let r = self.facts(file).reference(reference);
        // A name that its module keeps to itself is no field of a type outside the project: no
        // code here could write it as one.
        let outside = |a: &Atom| matches!(a, Atom::Ext(..));
        if self.is_private(&r.name) && !ty.is_empty() && ty.iter().all(outside) {
            return self.plain_ns(file, &r.name, r.span.start, r.namespace);
        }
        let answer = self.member_of(file, ty, r.span);
        let field = |entity: &Entity| {
            let mut kinds = entity.sites().iter().map(|s| self.def(*s).kind());
            kinds.any(|k| k == Some(DeclKind::Field))
        };
        let no_field = match &answer.outcome {
            Outcome::Resolved(Target::Entity(one)) => !field(one),
            Outcome::Ambiguous(all) => !all.iter().any(field),
            Outcome::Resolved(Target::BuiltinMember { .. }) => true,
            other => matches!(other, Outcome::Unresolved(Reason::MemberNotFound)),
        };
        if !no_field {
            return answer;
        }
        let known = |a: &Atom| matches!(a, Atom::Inst(..) | Atom::Class(_) | Atom::Builtin(..));
        if ty.iter().all(known) {
            self.plain_ns(file, &r.name, r.span.start, r.namespace)
        } else {
            Answer::unresolved(Reason::ReceiverUnknown)
        }
    }

    fn path_segment(&self, file: FileId, prefix: &str) -> Answer {
        match self.locate(file, prefix) {
            Located::File(unit) => Answer::target(Target::Module(unit), Route::Segment),
            Located::Outside(outside) => Answer::target(Target::Outside(outside), Route::Segment),
            Located::Folder(_) => Answer::unresolved(Reason::NamespaceFolder),
            Located::Missing => Answer::unresolved(Reason::ModuleNotFound),
        }
    }

    fn import_name(&self, file: FileId, binding: LocalDef, namespace: u8) -> Answer {
        match self.follow_ns(Self::id(file, binding), namespace) {
            Outcome::Resolved(Target::Module(unit)) => {
                Answer::target(Target::Module(unit), Route::Module)
            }
            other => Answer::new(other, Route::Import),
        }
    }

    /// The declarations that the member name at `member` denotes on the type of its object.
    pub(crate) fn member_of(&self, file: FileId, object: &Ty, member: Span) -> Answer {
        let name = self.facts(file).name_at(member).unwrap_or_default();
        let object = &self.through_pointers(object, name);
        if let [Atom::Module(unit)] = object.as_slice() {
            return self.module_member(*unit, name);
        }
        if let [Atom::OutsideModule(module)] = object.as_slice() {
            return self.outside_member(file, module, name);
        }
        if object.contains(&Atom::TooDeep) {
            return Answer::unresolved(Reason::TooDeep);
        }
        let unknown = |a: &Atom| matches!(a, Atom::Unknown | Atom::OutsideModule(_));
        // In a pack with a module tree a value has one type: several say that the code leaves it
        // open.
        let open = self.pack.modules.is_some() && object.len() > 1;
        if object.is_empty() || open || object.iter().any(unknown) {
            return Answer::unresolved(Reason::ReceiverUnknown);
        }
        let mut groups: Vec<Entity> = Vec::new();
        let mut unordered = false;
        let mut builtins: Vec<Target> = Vec::new();
        let mut outside_type = false;
        // The classes of one name can share the members that stand outside their bodies. A list
        // that the class before gave adds nothing.
        let mut previous = Vec::new();
        for atom in object {
            match atom {
                Atom::Inst(class, _) | Atom::Class(class) | Atom::Super(class) => {
                    let args = match atom {
                        Atom::Inst(_, args) => args.as_slice(),
                        _ => &[],
                    };
                    let search = if matches!(atom, Atom::Super(_)) {
                        Search::BasesOnly
                    } else {
                        Search::OwnAndBases
                    };
                    match self.members_at(file, member, *class, args, search) {
                        Lookup::Found(sites) => {
                            if sites != previous {
                                groups.extend(self.entities(&sites));
                                previous = sites;
                            }
                        }
                        Lookup::Poison => {
                            return Answer::unresolved(Reason::MemberMayBeInExternalBase);
                        }
                        Lookup::NoOrder(sites) if sites.is_empty() => {
                            return Answer::unresolved(Reason::NoClassOrder);
                        }
                        Lookup::NoOrder(sites) => {
                            unordered = true;
                            groups.extend(self.entities(&sites));
                        }
                        Lookup::TooDeep => return Answer::unresolved(Reason::TooDeep),
                        Lookup::Missing => {}
                    }
                }
                Atom::Module(_) => return Answer::unresolved(Reason::ModuleInUnion),
                Atom::Builtin(class, _) => {
                    if let Some((owner, kind)) = self.pack.builtin_classes.member(class, name) {
                        let target = Target::BuiltinMember {
                            class: owner.to_owned(),
                            kind,
                        };
                        if !builtins.contains(&target) {
                            builtins.push(target);
                        }
                    }
                }
                Atom::Ext(..) => outside_type = true,
                Atom::Func(..)
                | Atom::None
                | Atom::Unknown
                | Atom::TooDeep
                | Atom::OutsideModule(_) => {}
            }
        }
        // A built-in member is no candidate beside others: the answer names it alone, or it names
        // nothing. A type outside the project can have a member of its own.
        if !builtins.is_empty() && !outside_type {
            return match builtins.as_slice() {
                [one] if groups.is_empty() => Answer::target(one.clone(), Route::Builtin),
                _ if groups.is_empty() => Answer::unresolved(Reason::ConflictingBindings),
                _ => Answer::unresolved(Reason::PartlyOutside),
            };
        }
        // Several entities come from several classes: the object has one of these types.
        let mut answer = self.answer_of(groups, Reason::MemberNotFound, Route::Typed);
        if matches!(answer.outcome, Outcome::Ambiguous(_)) {
            let route = if unordered {
                Route::Unordered
            } else {
                Route::Union
            };
            answer.route = Some(route);
        }
        answer
    }

    /// The member of a module that lies outside the project, read from the module itself: a name
    /// in it, or a module path that the code imports. A member of that name is not followed.
    fn outside_member(&self, file: FileId, module: &Outside, name: &str) -> Answer {
        let target = self.imported_module(file, module, name).unwrap_or_else(|| {
            Outside::new(
                module.path().to_vec(),
                Some(name.to_owned()),
                module.listing(),
            )
        });
        Answer::target(Target::Outside(target), Route::Module)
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
    fn keyword(&self, file: FileId, name: &str, callee: Span) -> Answer {
        let mut groups: Vec<Entity> = Vec::new();
        let mut limit = None;
        let callee_ty = self.ty_of_callee(file, callee);
        if callee_ty.contains(&Atom::TooDeep) {
            return Answer::unresolved(Reason::TooDeep);
        }
        // A callee that is partly unknown names no parameter: the unknown part has its own.
        let part_unknown =
            |a: &Atom| matches!(a, Atom::Unknown | Atom::Inst(..) | Atom::OutsideModule(_));
        if callee_ty.iter().any(part_unknown) {
            return Answer::unresolved(Reason::CalleeUnknown);
        }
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
                Atom::Class(class) => match self.class_keyword(class, name) {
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

    /// The keywords of a call of a class name the parameters of its constructor. A class with no
    /// constructor takes keywords for its fields, when something can build a constructor from them:
    /// a base outside the project, or a decorator or a metaclass of a class in the order.
    fn class_keyword(&self, class: DefId, name: &str) -> Result<Vec<Entity>, Reason> {
        let Some(constructor) = self.pack.types.constructor.as_deref() else {
            return Ok(Vec::new());
        };
        match self.class_members(class, constructor, Search::OwnAndBases) {
            Lookup::Found(found) => self.constructor_keyword(&found, name),
            Lookup::Missing if self.has_built_class(class) => {
                self.fields_named(class, name, Chain::Known)
            }
            Lookup::Missing => Ok(Vec::new()),
            Lookup::Poison => match self.fields_named(class, name, Chain::Open)? {
                fields if fields.is_empty() => Err(Reason::CalleeUnknown),
                fields => Ok(fields),
            },
            Lookup::NoOrder(_) => Err(Reason::NoClassOrder),
            Lookup::TooDeep => Err(Reason::TooDeep),
        }
    }

    /// Something outside the body builds the class, or a class of the project that it derives from.
    fn has_built_class(&self, class: DefId) -> bool {
        let built = |c: &DefId| self.def(*c).decl().is_some_and(|d| d.built);
        self.lineage(class).is_ok_and(|all| all.iter().any(built))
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
    fn fields_named(&self, class: DefId, name: &str, chain: Chain) -> Result<Vec<Entity>, Reason> {
        let found = match self.class_members(class, name, Search::OwnAndBases) {
            Lookup::Found(found) => found,
            Lookup::TooDeep => return Err(Reason::TooDeep),
            Lookup::NoOrder(_) => return Err(Reason::NoClassOrder),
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
