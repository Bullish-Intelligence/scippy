//! The type layer, part two: the types of expressions, calls, members, loops, and indexes.
//!
//! A call gives the declared return type of its function, or the instance of its class. A
//! function with no written return type gives `Unknown`.

use scippy_model::DeclKind;

use crate::facts::{Def, Expr, RefKind, VALUES};
use crate::inventory::FileId;
use crate::members::{Lookup, Search};
use crate::modules::{Spot, Wide};
use crate::order::Ancestor;
use crate::outcome::{DefId, Outcome, Outside, Reason, Target};
use crate::resolver::{Resolver, in_own_value};
use crate::span::{Span, containing};
use crate::typing::{
    Atom, Ty, Union, builtin_value, extend_unique, pick, too_deep, unknown, unknown_after,
};

/// How many instances the search for the element of a loop follows. The evaluation frames do not
/// count these steps, and a method that returns its class with new arguments gives a new instance
/// each time.
const MAX_ITERATORS: usize = 32;

/// A call, and whether the code awaits its result.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Calling {
    Direct,
    Awaited,
}

impl Resolver<'_> {
    /// The type of an expression that the code reads as a value.
    pub fn ty_of_expr(&self, file: FileId, span: Span) -> Ty {
        if self.limit_hit() {
            return too_deep();
        }
        if !self.eval_begin() {
            return too_deep();
        }
        let ty = self.ty_of_expr_inner(file, span);
        if self.eval_end() { too_deep() } else { ty }
    }

    fn ty_of_expr_inner(&self, file: FileId, span: Span) -> Ty {
        let facts = self.facts(file);
        if let Some(class) = facts.literals.get(&span) {
            return builtin_value(class);
        }
        if let Some(expr) = facts.exprs.get(&span) {
            return self.ty_of_node(file, span, expr);
        }
        if let Some(&reference) = facts.index.qualified.get(&span) {
            let answer = self.resolve_reference_inner(file, reference);
            return self.ty_of_outcome(&answer.outcome);
        }
        match facts.ref_at(span) {
            Some(r) if facts.reference(r).kind == RefKind::Plain => self.ty_of_name(file, span),
            _ => unknown(),
        }
    }

    fn ty_of_node(&self, file: FileId, span: Span, expr: &Expr) -> Ty {
        match expr {
            Expr::Wrap { head } => self.ty_of_expr(file, *head),
            Expr::None => vec![Atom::None],
            Expr::Attr { head, member } => match self.path_part(file, *member) {
                Some(found) => self.ty_of_outcome(&found),
                None => {
                    let object = self.ty_of_expr(file, *head);
                    let name = self.facts(file).name_at(*member);
                    // A position in a tuple is no reference: its number stands in the text.
                    let text = self.file(file).text();
                    let position = text.get(member.start as usize..member.end as usize);
                    match position.and_then(|p| p.parse().ok()) {
                        Some(n) if name.is_none() && self.pack.modules.is_some() => {
                            self.tuple_at(&self.through_pointers(&object, ""), n)
                        }
                        _ => {
                            let name = name.unwrap_or_default().to_owned();
                            self.member_ty(file, &object, &name)
                        }
                    }
                }
            },
            Expr::Try { head } => self.opened(&self.ty_of_expr(file, *head)),
            Expr::Call { head } => self.call_ty(file, span, *head, Calling::Direct),
            Expr::Builtin { name, value } => {
                if self.names_builtin(file, *name) {
                    self.ty_of_node(file, span, value)
                } else {
                    self.call_ty(file, span, *name, Calling::Direct)
                }
            }
            Expr::Await { head } => match self.facts(file).exprs.get(head) {
                Some(Expr::Call { head: callee }) => {
                    self.call_ty(file, *head, *callee, Calling::Awaited)
                }
                _ => unknown(),
            },
            Expr::Index { head, args } => {
                let mut object = self.ty_of_expr(file, *head);
                if self.pack.modules.is_some() {
                    // A pointer passes an index on to the value that it holds.
                    object = self.through_pointers(&object, "");
                    if self.can_be_sliced(&object)
                        && !args.iter().all(|a| self.is_position(file, *a))
                    {
                        return unknown();
                    }
                }
                self.index_elem(&object)
            }
            Expr::Slice { head } => self.slice_of(self.ty_of_expr(file, *head)),
            Expr::Cast { ty } => self.converted(self.ty_of_annotation(file, *ty, None)),
            Expr::Element { .. } | Expr::Container { .. } => {
                self.ty_of_annotation(file, span, None)
            }
            Expr::Tuple(args) if self.pack.modules.is_some() => {
                let args = args.iter().map(|a| self.ty_of_expr(file, *a)).collect();
                self.tuple_of(args)
            }
            Expr::Union(_) | Expr::Tuple(_) | Expr::Str { .. } => unknown(),
        }
    }

    /// What the name at `member` means, when it is a part of a written path and no part of a
    /// value. Only a pack with a module tree resolves such a path as a whole.
    fn path_part(&self, file: FileId, member: Span) -> Option<Outcome> {
        self.pack.modules.as_ref()?;
        let facts = self.facts(file);
        let reference = facts.ref_at(member)?;
        matches!(facts.reference(reference).kind, RefKind::Scoped { .. })
            .then(|| self.resolve_reference_inner(file, reference).outcome)
    }

    /// Nothing but the built-ins binds the name at `span`.
    fn names_builtin(&self, file: FileId, span: Span) -> bool {
        let name = self.facts(file).name_at(span).unwrap_or_default();
        matches!(
            self.plain(file, name, span.start).outcome,
            Outcome::Resolved(Target::Builtin(_))
        )
    }

    /// The value of a conversion to `ty`. A grammar can read a call of a function with type
    /// arguments, `f[A, B](x)`, as a conversion: a conversion to a function is a call of it.
    fn converted(&self, ty: Ty) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let value = match &atom {
                Atom::Func(func, bound) => self.returned(*func, bound.as_deref(), Calling::Direct),
                _ => vec![atom],
            };
            extend_unique(&mut out, value);
        }
        out
    }

    /// A plain name: the type that a test narrows it to, or the type of its declaration.
    fn ty_of_name(&self, file: FileId, span: Span) -> Ty {
        let facts = self.facts(file);
        let name = facts.name_at(span).unwrap_or_default();
        let narrowed = facts
            .narrows
            .iter()
            .filter(|n| n.name == name && n.range.contains(span))
            .filter(|n| !self.bound_again(file, name, n.range, span))
            .min_by_key(|n| n.range.len());
        let declared = self.declared_ty(file, name, span);
        match narrowed {
            Some(narrow) => {
                let tested = self.ty_of_annotation(file, narrow.ty, None);
                self.narrowed_ty(declared, tested)
            }
            None => declared,
        }
    }

    /// The type of the declarations that bind the name where the code at `span` reads it.
    fn declared_ty(&self, file: FileId, name: &str, span: Span) -> Ty {
        let meant = self.meaning(file, name, span);
        if self.pack.modules.is_some() && self.a_macro_takes(file, name, span, &meant) {
            return unknown();
        }
        match meant {
            Outcome::Resolved(Target::Builtin(DeclKind::Class)) => {
                vec![Atom::Builtin(name.to_owned(), Vec::new())]
            }
            Outcome::Resolved(Target::Builtin(_)) => vec![Atom::Ext(name.to_owned(), Vec::new())],
            other => self.ty_of_outcome(&other),
        }
    }

    /// A macro can bind the name again between its declaration and the code at `span`.
    fn a_macro_takes(&self, file: FileId, name: &str, span: Span, meant: &Outcome) -> bool {
        let Outcome::Resolved(Target::Entity(entity)) = meant else {
            return false;
        };
        entity.sites().iter().any(|site| {
            let def = self.def(*site);
            def.is_local()
                && site.file() == file
                && self.macro_takes(file, name, def.name_span.end, span.start)
        })
    }

    /// The type of a name that a test narrows. A declared class that is the tested class or one
    /// of its subclasses stays: the test cannot make the name more general. Any other test gives
    /// the tested type.
    fn narrowed_ty(&self, declared: Ty, tested: Ty) -> Ty {
        let within = |d: &Atom| {
            let (Atom::Inst(class, _) | Atom::Class(class)) = d else {
                return false;
            };
            let Ok(lineage) = self.lineage(*class) else {
                return false;
            };
            tested.iter().any(|t| match t {
                Atom::Inst(c, _) | Atom::Class(c) => lineage.contains(c),
                _ => false,
            })
        };
        let kept: Ty = declared.into_iter().filter(|d| within(d)).collect();
        if kept.is_empty() { tested } else { kept }
    }

    /// The name binds again in the range of a test, before the code at `at`, or in a loop that
    /// holds the code and not the test. The test then shows nothing about the name there.
    fn bound_again(&self, file: FileId, name: &str, range: Span, at: Span) -> bool {
        let facts = self.facts(file);
        let scopes: Vec<_> = match self.plain(file, name, at.start).outcome {
            Outcome::Resolved(Target::Entity(entity)) => entity.sites().to_vec(),
            Outcome::Ambiguous(candidates) => candidates
                .iter()
                .flat_map(|e| e.sites().iter().copied())
                .collect(),
            _ => Vec::new(),
        }
        .iter()
        .map(|site| self.def(*site).scope)
        .collect();
        let again_in_loop = |def: &Def| {
            containing(&facts.loops, def.name_span)
                .is_some_and(|l| l.holds(at.start) && !l.holds(range.start))
        };
        facts
            .defs_named(name)
            .iter()
            .map(|l| facts.def(*l))
            .filter(|def| scopes.contains(&def.scope) && range.holds(def.name_span.start))
            .any(|def| {
                let before = def.name_span.start < at.start && !in_own_value(def, at.start);
                before || again_in_loop(def)
            })
    }

    /// The type of a call. `call` is the span of the whole call, and `callee` the span of the
    /// called expression.
    fn call_ty(&self, file: FileId, call: Span, callee: Span, calling: Calling) -> Ty {
        if calling == Calling::Direct
            && let Some(passed) = self.passed_call(file, callee)
        {
            return passed;
        }
        let callee_name = self.facts(file).name_at(callee).unwrap_or_default();
        if self.pack.types.super_names.iter().any(|s| s == callee_name) {
            return self.super_ty(file, call, callee);
        }
        // A call of a written container type converts or builds a value of it.
        if let Some(Expr::Container { .. }) = self.facts(file).exprs.get(&callee) {
            return self.ty_of_annotation(file, callee, None);
        }
        let mut out = Union::default();
        for atom in self.ty_of_callee(file, callee) {
            // A value of a class that names another type, such as a name for a function type, is
            // called as a value of that type.
            let atom = match &atom {
                Atom::Inst(class, _) => match self.written_as(*class).as_deref() {
                    Some([called @ Atom::Builtin(..)]) => called.clone(),
                    _ => atom,
                },
                _ => atom,
            };
            let result = match (&atom, calling) {
                (Atom::Class(class), Calling::Direct) => vec![Atom::Inst(*class, Vec::new())],
                (Atom::Func(func, bound), _) => self.returned(*func, bound.as_deref(), calling),
                (Atom::Builtin(class, args), _) if self.pack.types.call.contains_key(class) => {
                    let out = pick(args, self.pack.types.call[class]);
                    if out.is_empty() { unknown() } else { out }
                }
                (Atom::Builtin(class, _), Calling::Direct)
                    if !self.pack.types.wrapping_builtins.contains(class) =>
                {
                    builtin_value(class)
                }
                _ => unknown(),
            };
            out.extend(result);
        }
        out.into_ty()
    }

    /// A call whose result the type of the object alone gives: a method that takes the value out
    /// of a wrapper, or one that gives the type of its object. A type of the project that declares
    /// the method itself says what the method returns.
    fn passed_call(&self, file: FileId, callee: Span) -> Option<Ty> {
        let facts = self.facts(file);
        let reference = facts.reference(*facts.index.qualified.get(&callee)?);
        let RefKind::Qualified { object, .. } = reference.kind else {
            return None;
        };
        let (name, member) = (reference.name.as_str(), reference.span);
        if let Some(given) = self.given_by_standard(file, object, name) {
            return Some(given);
        }
        let types = &self.pack.types;
        let keeps = types.keeps_type.iter().any(|m| m == name);
        let opens = types
            .unwraps
            .values()
            .any(|own| own.iter().any(|m| m == name));
        if !(keeps || opens) {
            return None;
        }
        let object = self.ty_of_expr(file, object);
        match object.as_slice() {
            [Atom::Ext(path, _)]
                if types
                    .unwraps
                    .get(path)
                    .is_some_and(|own| own.iter().any(|m| m == name)) =>
            {
                Some(self.opened(&object))
            }
            [Atom::Ext(..)] if keeps => Some(object),
            [Atom::Inst(class, _)]
                if keeps && !self.declares(*class, name, (file, member.start)) =>
            {
                Some(object)
            }
            _ => None,
        }
    }

    /// The type has a declaration of the name, its own or one that an interface gives.
    fn declares(&self, class: DefId, name: &str, from: Spot) -> bool {
        let entity = self.entity_of(class);
        !self.parts_of_type(&entity, name, VALUES, from).is_empty()
    }

    /// The value that a wrapper of the pack holds.
    fn opened(&self, ty: &Ty) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let held = match atom {
                Atom::Ext(path, args) if self.pack.types.unwraps.contains_key(path) => {
                    args.first().cloned().unwrap_or_else(unknown)
                }
                other => unknown_after(other),
            };
            extend_unique(&mut out, held);
        }
        out
    }

    /// The type that a member called `name` is read from. A pointer of the pack passes it on to
    /// the value that it holds, unless the member is one of its own.
    pub(crate) fn through_pointers(&self, ty: &Ty, name: &str) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let read = match atom {
                Atom::Ext(path, args)
                    if self
                        .pack
                        .types
                        .pointers
                        .get(path)
                        .is_some_and(|own| !own.iter().any(|m| m == name))
                        // An implementation for the pointer comes before those of its value.
                        && !self.wide_declares(&Wide::Outside(path.clone()), name) =>
                {
                    let held = args.first().cloned().unwrap_or_else(unknown);
                    self.through_pointers(&held, name)
                }
                other => vec![other.clone()],
            };
            extend_unique(&mut out, read);
        }
        out
    }

    /// What the call that names the base classes gives: the classes after the class of the code in
    /// its order. A call that names no class and no object, in a function with no parameter, has
    /// no object to take the order from. It gives each base of the class.
    fn super_ty(&self, file: FileId, call: Span, callee: Span) -> Ty {
        let Some(class) = self.class_at(file, callee.start) else {
            return unknown();
        };
        let refs = &self.facts(file).refs;
        let after = refs.partition_point(|r| r.span.start < callee.end);
        let has_arguments = refs.get(after).is_some_and(|r| r.span.start < call.end);
        if has_arguments || self.in_function_with_parameters(file, callee.start) {
            return vec![Atom::Super(class)];
        }
        let Ok(bases) = self.bases_of(class) else {
            return too_deep();
        };
        let mut out = Ty::new();
        for base in bases {
            match base {
                Ancestor::Class(c) => extend_unique(&mut out, [Atom::Inst(c, Vec::new())]),
                Ancestor::Choice(all) => {
                    let each = all.into_iter().map(|c| Atom::Inst(c, Vec::new()));
                    extend_unique(&mut out, each);
                }
                Ancestor::Outside(text) if !self.adds_no_members(&text) => {
                    extend_unique(&mut out, [Atom::Unknown]);
                }
                Ancestor::Outside(_) => {}
            }
        }
        out
    }

    /// The innermost declared function around `pos` has a parameter.
    fn in_function_with_parameters(&self, file: FileId, pos: u32) -> bool {
        let facts = self.facts(file);
        let function = facts
            .defs
            .iter()
            .filter(|d| d.kind() == Some(DeclKind::Function) && d.extent.holds(pos))
            .min_by_key(|d| d.extent.len());
        function
            .and_then(|f| facts.scope_of_extent(f.extent))
            .is_some_and(|scope| facts.index.parameters.contains_key(&scope))
    }

    /// The type of the called expression. A class or a function with type arguments,
    /// `Box[int]()`, calls the class or the function.
    pub(crate) fn ty_of_callee(&self, file: FileId, callee: Span) -> Ty {
        if let Some(Expr::Index { head, .. }) = self.facts(file).exprs.get(&callee)
            && let ty @ [Atom::Class(_) | Atom::Func(..)] = self.ty_of_expr(file, *head).as_slice()
        {
            return ty.to_vec();
        }
        self.ty_of_expr(file, callee)
    }

    /// The written return type of a function. An async function gives it to a call that the
    /// code awaits, and a plain function gives it to a call that it does not await.
    fn returned(&self, func: DefId, bound: Option<&Atom>, calling: Calling) -> Ty {
        let Some(written) = self.def(func).written() else {
            return unknown();
        };
        let awaited = calling == Calling::Awaited;
        match written.returns {
            Some(returns) if written.is_async == awaited => {
                if self.names_implementer(func.file(), returns) {
                    return unknown();
                }
                let holder = bound.cloned().or_else(|| self.owner_atom(func));
                self.outward_ty(func.file(), returns, holder)
            }
            _ => unknown(),
        }
    }

    /// The written type names the own type of an interface: it stands for the type of each
    /// implementer, which the code of a call does not say here.
    fn names_implementer(&self, file: FileId, written: Span) -> bool {
        let Some(words) = &self.pack.modules else {
            return false;
        };
        let refs = &self.facts(file).refs;
        let first = refs.partition_point(|r| r.span.start < written.start);
        let inside = refs[first..]
            .iter()
            .take_while(|r| r.span.end <= written.end);
        inside.filter(|r| r.name == words.own_type).any(|r| {
            self.type_around(file, r.span.start)
                .is_some_and(|t| self.def(t).kind() == Some(DeclKind::Interface))
        })
    }

    /// The instance type of the class that holds a method.
    fn owner_atom(&self, method: DefId) -> Option<Atom> {
        self.class_at(method.file(), self.def(method).name_span.start)
            .map(|class| Atom::Inst(class, Vec::new()))
    }

    /// Element `n` of a tuple type.
    pub fn tuple_at(&self, ty: &Ty, n: usize) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let element = match atom {
                Atom::Ext(name, args) | Atom::Builtin(name, args)
                    if self.pack.types.tuples.contains(name) && n < args.len() =>
                {
                    args[n].clone()
                }
                other => unknown_after(other),
            };
            extend_unique(&mut out, element);
        }
        out
    }

    /// The types of the element that a loop over `ty` yields.
    pub fn iter_elem(&self, ty: &Ty) -> Ty {
        self.iter_elem_after(ty, &mut Vec::new())
    }

    /// `seen` holds the instances whose iteration method the search has followed, and whether
    /// that search has ended.
    fn iter_elem_after(&self, ty: &Ty, seen: &mut Vec<(Atom, bool)>) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let element = match atom {
                Atom::Ext(..) if self.pack.modules.is_some() => self.standard_element(atom),
                Atom::Ext(name, args) | Atom::Builtin(name, args) => self
                    .pack
                    .types
                    .iterate
                    .get(name)
                    .map_or_else(unknown, |p| pick(args, *p)),
                Atom::Inst(class, _) => self.iterated_instance(atom, *class, seen),
                other => unknown_after(other),
            };
            extend_unique(&mut out, element);
        }
        out
    }

    /// An instance that declares an iteration method with a written return type. An iterator
    /// gives itself, or an instance that leads back to it: the return types then never name the
    /// element, so it is unknown. An instance whose search has ended adds nothing: the answer
    /// holds its elements already.
    fn iterated_instance(&self, atom: &Atom, class: DefId, seen: &mut Vec<(Atom, bool)>) -> Ty {
        if let Some((_, ended)) = seen.iter().find(|(known, _)| known == atom) {
            return if *ended { Ty::new() } else { unknown() };
        }
        if seen.len() >= MAX_ITERATORS {
            return too_deep();
        }
        let place = seen.len();
        seen.push((atom.clone(), false));
        let element = match self.written_member(class, &self.pack.types.iter_methods) {
            Ok(Some(method)) => self.iter_elem_after(&self.returned_by(method, atom), seen),
            Ok(None) => match self.written_as(class) {
                Some(ty) => self.iter_elem_after(&ty, seen),
                None => unknown(),
            },
            Err(limit) => limit,
        };
        seen[place].1 = true;
        element
    }

    /// The first of the named members that the class declares, when it declares it once and
    /// writes a return type for it. A limit of the class order gives the type of the limit.
    fn written_member(&self, class: DefId, names: &[String]) -> Result<Option<DefId>, Ty> {
        for name in names {
            match self.class_members(class, name, Search::OwnAndBases) {
                Lookup::Found(found) => {
                    let written = |one: &DefId| {
                        self.def(*one)
                            .written()
                            .is_some_and(|w| w.returns.is_some())
                    };
                    return Ok(match found.as_slice() {
                        [one] if written(one) => Some(*one),
                        _ => None,
                    });
                }
                Lookup::TooDeep => return Err(too_deep()),
                Lookup::NoOrder(_) => return Err(unknown()),
                Lookup::Poison | Lookup::Missing => {}
            }
        }
        Ok(None)
    }

    fn returned_by(&self, method: DefId, holder: &Atom) -> Ty {
        match self.def(method).written().and_then(|w| w.returns) {
            Some(returns) => self.outward_ty(method.file(), returns, Some(holder.clone())),
            None => unknown(),
        }
    }

    pub fn index_elem(&self, ty: &Ty) -> Ty {
        self.index_elem_after(ty, MAX_ITERATORS)
    }

    /// `left` bounds the written types that name each other.
    fn index_elem_after(&self, ty: &Ty, left: usize) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let element = match atom {
                Atom::Ext(name, args) | Atom::Builtin(name, args) => self
                    .pack
                    .types
                    .index
                    .get(name)
                    .map_or_else(unknown, |p| pick(args, *p)),
                Atom::Inst(class, _) => match self.written_as(*class) {
                    Some(_) if left == 0 => too_deep(),
                    Some(ty) => self.index_elem_after(&ty, left - 1),
                    None => unknown(),
                },
                other => unknown_after(other),
            };
            extend_unique(&mut out, element);
        }
        out
    }

    /// What a class is declared as, when the code writes a type for it, such as a name for a list
    /// of another type. An index and a loop read an instance as a value of that type.
    pub(crate) fn written_as(&self, class: DefId) -> Option<Ty> {
        let ty = self.def(class).written()?.ty?;
        Some(self.ty_of_annotation(class.file(), ty, None))
    }

    /// A part of a container: a slice of a built-in value, or of one outside the project, is of
    /// the same type. What a class of the project gives, its code decides.
    fn slice_of(&self, ty: Ty) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let part = match atom {
                Atom::Builtin(..) | Atom::Ext(..) | Atom::None | Atom::TooDeep => vec![atom],
                _ => unknown(),
            };
            extend_unique(&mut out, part);
        }
        out
    }

    /// What `with x as y` binds: the result of the enter member.
    pub fn enter_ty(&self, ty: &Ty) -> Ty {
        let mut out = Ty::new();
        for atom in ty {
            let entered = match atom {
                Atom::Inst(class, _) => match self.written_member(*class, &self.pack.types.enter) {
                    Ok(Some(method)) => self.returned_by(method, atom),
                    Ok(None) => unknown(),
                    Err(limit) => limit,
                },
                other => unknown_after(other),
            };
            extend_unique(&mut out, entered);
        }
        out
    }

    /// The type of the member `name` of every atom of `object`.
    pub fn member_ty(&self, file: FileId, object: &Ty, name: &str) -> Ty {
        let mut out = Union::default();
        for atom in object {
            let member = match atom {
                Atom::Module(unit) => self.module_member_ty(*unit, name),
                Atom::OutsideModule(module) => self
                    .imported_module(file, module, name)
                    .map_or_else(unknown, |m| vec![Atom::OutsideModule(m)]),
                Atom::Inst(class, _) | Atom::Class(class) | Atom::Super(class) => {
                    let search = if matches!(atom, Atom::Super(_)) {
                        Search::BasesOnly
                    } else {
                        Search::OwnAndBases
                    };
                    self.class_member_ty(atom, *class, name, search)
                }
                // The file of the built-in classes writes no types, so a member of one is a
                // name outside the project too.
                Atom::Ext(..) | Atom::Builtin(..) | Atom::None => {
                    vec![Atom::Ext(name.to_owned(), Vec::new())]
                }
                Atom::Func(..) | Atom::Unknown => unknown(),
                Atom::TooDeep => too_deep(),
            };
            out.extend(member);
        }
        out.into_ty()
    }

    /// The module path `module.name` when the code of the file imports it as a module path.
    pub fn imported_module(&self, file: FileId, module: &Outside, name: &str) -> Option<Outside> {
        let sep = &self.pack.paths.as_ref()?.separator;
        let mut path = module.path().to_vec();
        path.push(name.to_owned());
        self.facts(file)
            .imported_paths
            .contains(&path.join(sep))
            .then(|| {
                let package = module.package().map(|(n, v)| (n.to_owned(), v.to_owned()));
                Outside::new(path, None, module.listing()).in_package(package)
            })
    }

    fn module_member_ty(&self, unit: FileId, name: &str) -> Ty {
        match self.top_member(unit, name) {
            Outcome::Unresolved(Reason::NameNotInModule) => self
                .child_module(unit, name)
                .map_or_else(unknown, |child| vec![Atom::Module(child)]),
            found => self.ty_of_outcome(&found),
        }
    }

    fn class_member_ty(&self, owner: &Atom, class: DefId, name: &str, search: Search) -> Ty {
        let found = match self.class_members(class, name, search) {
            Lookup::Found(found) => found,
            Lookup::TooDeep => return too_deep(),
            // A class that has no such member adds nothing: the value is not of that class
            // where the code reads the member.
            Lookup::Missing => return Ty::new(),
            Lookup::Poison | Lookup::NoOrder(_) => return unknown(),
        };
        let mut out = Union::default();
        for member in found {
            let ty = if self.is_callable(member) {
                self.method_ty(owner, member)
            } else {
                self.def_ty(member)
            };
            out.extend(ty);
        }
        out.into_ty()
    }

    /// A method is a function bound to its owner. Reading a property calls it.
    fn method_ty(&self, owner: &Atom, method: DefId) -> Ty {
        let written = self.def(method).written();
        if written.is_some_and(|w| w.property) && matches!(owner, Atom::Inst(..)) {
            return self.returned_by(method, owner);
        }
        vec![Atom::Func(method, Some(Box::new(owner.clone())))]
    }
}
