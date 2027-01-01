//! The type layer, part one: the types that the code writes.
//!
//! The layer follows written facts only: annotations, declared return types, constructor
//! calls, declared bases, and tests that narrow a name. It never infers a return type from the body of a
//! function, never follows control flow, and never solves a type variable. A name with no
//! written type has the type `Unknown`, and every answer that depends on it stays unresolved.

use std::collections::{HashMap, HashSet};

use scippy_model::DeclKind;

use crate::capture::{Packing, Receiver};
use crate::facts::{Binding, Expr, RefKind, Written};
use crate::inventory::FileId;
use crate::modules::Place;
use crate::outcome::{DefId, Outcome, Outside, Reason, Target};
use crate::resolver::{QueryKey, QueryValue, Resolver};
use crate::span::Span;
use crate::tables::Pick;

/// What an expression can be.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Atom {
    /// An instance of a class of the project, with the type arguments that the code wrote.
    Inst(DefId, Vec<Ty>),
    Class(DefId),
    /// A function, and the instance that it is bound to.
    Func(DefId, Option<Box<Atom>>),
    Module(FileId),
    /// A name outside the project, with the arguments that the code wrote.
    Ext(String, Vec<Ty>),
    /// A built-in class, or a value of it, with the arguments that the code wrote.
    Builtin(String, Vec<Ty>),
    None,
    /// The base classes of the class that holds the code.
    Super(DefId),
    /// The code does not say.
    Unknown,
    /// A search for the type stopped at a depth limit.
    TooDeep,
    /// A module that lies outside the project. Only a member read from it alone is resolved: in
    /// a union it says nothing.
    OutsideModule(Outside),
}

/// A union of atoms. An empty type says nothing.
pub(crate) type Ty = Vec<Atom>;

/// Add the atoms that the type does not hold yet.
pub(crate) fn extend_unique(into: &mut Ty, atoms: impl IntoIterator<Item = Atom>) {
    for atom in atoms {
        if !into.contains(&atom) {
            into.push(atom);
        }
    }
}

/// The length from which a union keeps a set of its atoms.
const SHORT_UNION: usize = 16;

/// A union that many types add to, such as the types of all declarations of a name. A long one
/// keeps a set of its atoms, so adding to it does not take longer as it grows.
#[derive(Default)]
pub(crate) struct Union {
    atoms: Ty,
    held: HashSet<Atom>,
}

impl Union {
    pub fn extend(&mut self, atoms: impl IntoIterator<Item = Atom>) {
        for atom in atoms {
            if self.atoms.len() < SHORT_UNION {
                extend_unique(&mut self.atoms, [atom]);
                continue;
            }
            if self.held.is_empty() {
                self.held.extend(self.atoms.iter().cloned());
            }
            if self.held.insert(atom.clone()) {
                self.atoms.push(atom);
            }
        }
    }

    pub fn into_ty(self) -> Ty {
        self.atoms
    }
}

pub(crate) fn unknown() -> Ty {
    vec![Atom::Unknown]
}

pub(crate) fn too_deep() -> Ty {
    vec![Atom::TooDeep]
}

/// The type of what an atom with no member or element gives: unknown, or the limit that the
/// atom already reached.
pub(crate) fn unknown_after(atom: &Atom) -> Ty {
    if *atom == Atom::TooDeep {
        too_deep()
    } else {
        unknown()
    }
}

/// The arguments that `pick` names.
pub(crate) fn pick(args: &[Ty], pick: Pick) -> Ty {
    let mut out = Ty::new();
    for (i, arg) in args.iter().enumerate() {
        if pick == Pick::All || pick == Pick::Nth(i) {
            extend_unique(&mut out, arg.iter().cloned());
        }
    }
    out
}

/// A value of a built-in class that the code writes or builds: what it holds is unknown.
pub(crate) fn builtin_value(class: &str) -> Ty {
    vec![Atom::Builtin(class.to_owned(), vec![unknown(), unknown()])]
}

/// A class that stands for its instances when a type names it.
fn instance(atom: Atom) -> Ty {
    match atom {
        Atom::Class(class) => vec![Atom::Inst(class, Vec::new())],
        other => vec![other],
    }
}

impl Resolver<'_> {
    /// The type of what an outcome names.
    pub fn ty_of_outcome(&self, outcome: &Outcome) -> Ty {
        match outcome {
            Outcome::Resolved(Target::Entity(entity)) => self.defs_ty(entity.sites()),
            Outcome::Resolved(Target::Module(file)) => vec![Atom::Module(*file)],
            Outcome::Ambiguous(candidates) => {
                let sites: Vec<DefId> = candidates
                    .iter()
                    .flat_map(|e| e.sites().iter().copied())
                    .collect();
                self.defs_ty(&sites)
            }
            Outcome::Unresolved(Reason::TooDeep) => too_deep(),
            Outcome::Resolved(Target::Outside(o)) if o.name().is_none() => {
                vec![Atom::OutsideModule(o.clone())]
            }
            Outcome::Resolved(
                Target::Builtin(_) | Target::BuiltinMember { .. } | Target::Outside(_),
            )
            | Outcome::Unresolved(_) => unknown(),
        }
    }

    /// The type of a name that several declarations bind. A written type wins, unless it is
    /// that of a class, which is a type of its own beside the other classes of the name, such as
    /// in two files that a build chooses between.
    fn defs_ty(&self, ids: &[DefId]) -> Ty {
        let written: Vec<DefId> = ids
            .iter()
            .copied()
            .filter(|id| self.def(*id).written().is_some_and(|w| w.ty.is_some()))
            .collect();
        let classes_only = written.iter().all(|id| self.member_scope(*id).is_some());
        let used = if classes_only { ids } else { &written };
        let mut out = Union::default();
        for id in used {
            out.extend(self.def_ty(*id));
        }
        out.into_ty()
    }

    /// What a name in the code means: in a pack with a module tree what its reference resolves
    /// to, and else what the name means where it stands.
    pub(crate) fn meaning(&self, file: FileId, name: &str, span: Span) -> Outcome {
        let facts = self.facts(file);
        let reference = facts.ref_at(span);
        match reference {
            Some(r) if self.pack.modules.is_some() => self.resolve_reference_inner(file, r).outcome,
            _ => {
                let namespace = reference.map_or(0, |r| facts.reference(r).namespace);
                self.plain_ns(file, name, span.start, namespace).outcome
            }
        }
    }

    /// The type of a written type that other code reads, such as a return type or the type of a
    /// field. A type variable says nothing there: a call or an instance fixes it.
    pub(crate) fn outward_ty(&self, file: FileId, span: Span, holder: Option<Atom>) -> Ty {
        if self.pack.modules.is_some() {
            let ty = self.ty_of_annotation(file, span, holder);
            return ty.into_iter().map(|atom| self.closed(atom)).collect();
        }
        if self.names_open_variable(file, span, holder.as_ref()) {
            return unknown();
        }
        self.ty_of_annotation(file, span, holder)
    }

    /// The atom with each type variable in it unknown.
    fn closed(&self, atom: Atom) -> Atom {
        let all = |args: Vec<Ty>| {
            let close = |arg: Ty| arg.into_iter().map(|a| self.closed(a)).collect();
            args.into_iter().map(close).collect()
        };
        match atom {
            Atom::Inst(class, _) if self.def(class).kind() == Some(DeclKind::TypeParameter) => {
                Atom::Unknown
            }
            Atom::Inst(class, args) => Atom::Inst(class, all(args)),
            Atom::Ext(name, args) => Atom::Ext(name, all(args)),
            other => other,
        }
    }

    /// A written type in a pack with a module tree: the type or the path that it names, with its
    /// arguments.
    fn placed_ty(&self, file: FileId, span: Span) -> Ty {
        match self.facts(file).exprs.get(&span) {
            Some(Expr::Wrap { head }) => self.ty_of_annotation(file, *head, None),
            Some(Expr::Tuple(args)) => {
                let args = self.annotation_args(file, args, None);
                self.tuple_of(args)
            }
            Some(Expr::Container { class, args }) => {
                let args = self.annotation_args(file, args, None);
                vec![Atom::Ext(class.clone(), args)]
            }
            Some(Expr::Index { head, args }) => {
                let args = self.annotation_args(file, args, None);
                self.named_type(file, *head, args)
            }
            _ => self.named_type(file, span, Vec::new()),
        }
    }

    fn named_type(&self, file: FileId, span: Span, args: Vec<Ty>) -> Ty {
        let path = match self.place_at(file, span) {
            Place::Type(entity) => {
                // Each declaration of a name can stand for another type.
                let mut out = Ty::new();
                for &id in entity.sites() {
                    let one = if self.pack.modules.is_some()
                        && (self.has_other_twin(id) || self.a_macro_declares(file, span, id))
                    {
                        unknown()
                    } else {
                        self.project_type(id, args.clone())
                    };
                    extend_unique(&mut out, one);
                    if self.def(id).kind() != Some(DeclKind::TypeAlias) {
                        break;
                    }
                }
                return out;
            }
            Place::Outside(path, _) => {
                let paths = self.pack.paths.as_ref();
                paths.map(|p| path.join(&p.separator))
            }
            // A name that nothing binds is one that every module has. A module tree has no other
            // ones, so there it stands for the type that it names.
            Place::No(Reason::NoBinding) => self.facts(file).name_at(span).and_then(|n| {
                let listed = self.pack.types.prelude.get(n).cloned();
                listed.or_else(|| self.pack.modules.is_some().then(|| n.to_owned()))
            }),
            Place::No(_)
                if self.pack.modules.is_some() && self.facts(file).ref_at(span).is_none() =>
            {
                // A word with no reference, such as the name of a primitive type.
                let word = self.words_in(file, span).next().unwrap_or_default();
                (word == self.file(file).slice(span)).then(|| word.to_owned())
            }
            Place::Module(_) | Place::Block(..) | Place::No(_) => None,
        };
        path.map_or_else(unknown, |path| vec![Atom::Ext(path, args)])
    }

    /// A type of the project with the arguments that the code wrote. A name for another type
    /// stands for that type, with the arguments in the places of its own parameters.
    fn project_type(&self, id: DefId, args: Vec<Ty>) -> Ty {
        let def = self.def(id);
        if def.kind() != Some(DeclKind::TypeAlias) {
            return vec![Atom::Inst(id, args)];
        }
        let Some(aliased) = def.written().and_then(|w| w.ty) else {
            return unknown();
        };
        let ty = self.ty_of_annotation(id.file(), aliased, None);
        let parameters = self.parameters_of(id);
        // More arguments than parameters: the code does not say which name is meant.
        if args.len() > parameters.len() {
            return unknown();
        }
        if parameters.is_empty() {
            return ty;
        }
        let mut given = args.into_iter();
        let mut bound: HashMap<DefId, Ty> = HashMap::new();
        for parameter in parameters {
            // A parameter with no argument has its default, which can name an earlier one.
            let value = given.next().unwrap_or_else(|| {
                let written = self.def(parameter).written();
                written
                    .and_then(|w| w.parts.first())
                    .map_or_else(unknown, |&default| {
                        let ty = self.ty_of_annotation(parameter.file(), default, None);
                        substituted(ty, &bound)
                    })
            });
            bound.insert(parameter, value);
        }
        let ty = substituted(ty, &bound);
        // A name that takes its argument twice doubles the type at each step.
        let mut room = MAX_ARGUMENT_ATOMS;
        if fits(&ty, &mut room) { ty } else { unknown() }
    }

    /// The generic parameters of a declaration, in the order in which its head writes them.
    /// Lifetimes are none: a written type gives no argument for them here.
    fn parameters_of(&self, id: DefId) -> Vec<DefId> {
        let facts = self.facts(id.file());
        let extent = self.def(id).extent;
        let mut found: Vec<(u32, DefId)> = facts
            .def_ids()
            .filter(|local| {
                let def = facts.def(*local);
                def.kind() == Some(DeclKind::TypeParameter) && extent.contains(def.extent)
            })
            .map(|local| {
                let file = id.file();
                (facts.def(local).name_span.start, DefId { file, local })
            })
            .collect();
        found.sort_by_key(|(start, _)| *start);
        found.into_iter().map(|(_, id)| id).collect()
    }

    /// The type of a declaration. A name that depends on its own type has the least type that
    /// holds all of its sources: a cycle adds nothing.
    pub fn def_ty(&self, id: DefId) -> Ty {
        let value = self.queries.get(QueryKey::Type(id), self);
        match value {
            _ if self.limit_hit() => too_deep(),
            QueryValue::Type(ty) => ty,
            QueryValue::Outcome(_) | QueryValue::Order(_) => unknown(),
        }
    }

    pub(crate) fn compute_def_ty(&self, id: DefId) -> Ty {
        let def = self.def(id);
        let written = match &def.binding {
            Binding::Imported(_) => return self.ty_of_outcome(&self.follow(id)),
            Binding::ModuleFile { .. } => return unknown(),
            Binding::Declared(decl) => &decl.written,
        };
        if self.is_callable(id) {
            return vec![Atom::Func(id, None)];
        }
        if self.member_scope(id).is_some() {
            return vec![Atom::Class(id)];
        }
        if let Some(receiver) = written.receiver {
            return self.receiver_ty(id, receiver, written.ty);
        }
        if let Some(ty) = written.ty {
            // A field is read through a value, also where the scope of its type holds no
            // members.
            let field = self.pack.modules.is_some() && def.kind() == Some(DeclKind::Field);
            let ty = if field || self.is_member(id) {
                self.outward_ty(id.file(), ty, None)
            } else {
                self.ty_of_annotation(id.file(), ty, None)
            };
            return self.packed(written.packing, ty);
        }
        if let Some(pattern) = &written.pattern {
            return self.pattern_ty(id.file(), pattern);
        }
        self.ty_of_assignment(id, written)
    }

    /// The declaration lies in the body of a class: other code reads it through an instance.
    fn is_member(&self, id: DefId) -> bool {
        self.facts(id.file()).scope(self.def(id).scope).members
    }

    /// The first parameter of a method holds the instance, or the class. A type that the code
    /// writes on the parameter wins, when it names a class of the project. A written type that
    /// names nothing the engine knows, such as a type variable with no bound, says nothing.
    fn receiver_ty(&self, id: DefId, receiver: Receiver, written: Option<Span>) -> Ty {
        let facts = self.facts(id.file());
        let def = self.def(id);
        if self.pack.modules.is_some() {
            return self.self_ty(id.file(), def.name_span.start);
        }
        let around = facts.scope(def.scope).parent;
        let class = around
            .filter(|p| facts.scope(*p).members)
            .and_then(|p| self.class_of_scope(id.file(), p));
        let Some(class) = class else {
            return unknown();
        };
        let instance = Atom::Inst(class, Vec::new());
        if let Some(span) = written {
            let ty = self.ty_of_annotation(id.file(), span, Some(instance.clone()));
            if ty.iter().any(names_a_class) {
                return ty;
            }
        }
        match receiver {
            Receiver::Instance => vec![instance],
            Receiver::Class => vec![Atom::Class(class)],
        }
    }

    /// A parameter that collects extra positional arguments holds a tuple of its written type. One that
    /// collects extra keyword arguments holds a mapping from text to its written type.
    fn packed(&self, packing: Option<Packing>, element: Ty) -> Ty {
        let (Some(packing), Some(names)) = (packing, &self.pack.types.packing) else {
            return element;
        };
        match packing {
            Packing::Positional => vec![self.named_ty(&names.positional, vec![element])],
            Packing::Keyword => {
                let keys = vec![self.named_ty(&names.keys, Vec::new())];
                vec![self.named_ty(&names.keyword, vec![keys, element])]
            }
        }
    }

    /// A name that the pack writes for a type: a built-in class, or a name outside the project.
    fn named_ty(&self, name: &str, args: Vec<Ty>) -> Atom {
        if self.pack.builtins.get(name) == Some(&DeclKind::Class) {
            Atom::Builtin(name.to_owned(), args)
        } else {
            Atom::Ext(name.to_owned(), args)
        }
    }

    /// The type of a name with no annotation: the values that the code assigns to it, the
    /// elements of the loop that binds it, or what the `with` block enters.
    fn ty_of_assignment(&self, id: DefId, written: &Written) -> Ty {
        let file = id.file();
        if !written.values.is_empty() {
            let mut out = Ty::new();
            for &value in &written.values {
                let ty = self.ty_of_expr(file, value);
                extend_unique(&mut out, self.element_of(ty, written.element));
            }
            return out;
        }
        if let Some(iter) = written.iter {
            let elements = self.iter_elem(&self.ty_of_expr(file, iter));
            return self.element_of(elements, written.element);
        }
        if let Some(enter) = written.enter {
            return self.enter_ty(&self.ty_of_expr(file, enter));
        }
        unknown()
    }

    /// `a, b = value`: element `n` of the type, or the whole type for a plain name.
    fn element_of(&self, ty: Ty, element: Option<usize>) -> Ty {
        match element {
            Some(n) => self.tuple_at(&ty, n),
            None => ty,
        }
    }

    /// The type that a written annotation names. Names outside the project are `Ext`.
    pub fn ty_of_annotation(&self, file: FileId, span: Span, holder: Option<Atom>) -> Ty {
        if self.limit_hit() {
            return too_deep();
        }
        if !self.eval_begin() {
            return too_deep();
        }
        let ty = self.ty_of_annotation_inner(file, span, holder);
        if self.eval_end() { too_deep() } else { ty }
    }

    fn ty_of_annotation_inner(&self, file: FileId, span: Span, holder: Option<Atom>) -> Ty {
        if let Some(class) = self.written_class(file, span) {
            return vec![Atom::Inst(class, Vec::new())];
        }
        if self.pack.modules.is_some() {
            return self.placed_ty(file, span);
        }
        let Some(expr) = self.facts(file).exprs.get(&span) else {
            return self.annotation_name(file, span, holder);
        };
        match expr {
            Expr::Wrap { head } => self.ty_of_annotation(file, *head, holder),
            Expr::None => vec![Atom::None],
            Expr::Union(args) | Expr::Tuple(args) => {
                let mut out = Ty::new();
                for arg in args {
                    extend_unique(&mut out, self.ty_of_annotation(file, *arg, holder.clone()));
                }
                out
            }
            Expr::Str { content } => self.ty_of_annotation(file, *content, holder),
            Expr::Index { head, args } => self.generic_annotation(file, *head, args, holder),
            Expr::Attr { .. } => {
                let ty = self.ty_of_expr(file, span);
                if ty.iter().all(|a| matches!(a, Atom::Unknown)) {
                    let last = self.last_name(file, span);
                    return vec![Atom::Ext(last, Vec::new())];
                }
                ty.into_iter().flat_map(instance).collect()
            }
            Expr::Cast { ty } => self.ty_of_annotation(file, *ty, holder),
            Expr::Element { head, key } => {
                let container = self.ty_of_annotation(file, *head, holder);
                if *key {
                    self.iter_elem(&container)
                } else {
                    self.index_elem(&container)
                }
            }
            Expr::Container { class, args } => {
                let mut args = self.annotation_args(file, args, holder);
                // A list of one type with no name, such as one result in parentheses, is no
                // tuple: it is that type.
                if args.len() == 1 && self.pack.types.tuples.contains(class) {
                    return args.remove(0);
                }
                vec![Atom::Builtin(class.clone(), args)]
            }
            Expr::Call { .. }
            | Expr::Builtin { .. }
            | Expr::Await { .. }
            | Expr::Try { .. }
            | Expr::Slice { .. } => unknown(),
        }
    }

    /// The class without a name that the written type at `span` declares.
    pub(crate) fn written_class(&self, file: FileId, span: Span) -> Option<DefId> {
        let facts = self.facts(file);
        let local = *facts.index.by_extent.get(&span)?;
        let unnamed = facts.def(local).decl().is_some_and(|d| d.unnamed);
        unnamed.then_some(DefId { file, local })
    }

    /// The types of the arguments of a written type. Too large arguments are unknown.
    fn annotation_args(&self, file: FileId, args: &[Span], holder: Option<Atom>) -> Vec<Ty> {
        let args: Vec<Ty> = args
            .iter()
            .map(|a| self.ty_of_annotation(file, *a, holder.clone()))
            .collect();
        let mut room = MAX_ARGUMENT_ATOMS;
        if args.iter().all(|arg| fits(arg, &mut room)) {
            args
        } else {
            vec![unknown(); args.len()]
        }
    }

    /// A plain name in an annotation.
    fn annotation_name(&self, file: FileId, span: Span, holder: Option<Atom>) -> Ty {
        let Some(name) = self.facts(file).name_at(span) else {
            return unknown();
        };
        let name = name.to_owned();
        let types = &self.pack.types;
        let name_text = name.as_str();
        if let (true, Some(holder)) = (types.self_names.iter().any(|s| s == name_text), &holder) {
            return vec![holder.clone()];
        }
        if let Some(holder) = holder.filter(|h| self.is_receiver_variable(file, name_text, span, h))
        {
            return vec![holder];
        }
        if let Some(ty) = self.type_param_ty(file, name_text, span) {
            return ty;
        }
        let namespace = self
            .facts(file)
            .ref_at(span)
            .map_or(0, |r| self.facts(file).reference(r).namespace);
        let answer = self.plain_ns(file, name_text, span.start, namespace);
        match &answer.outcome {
            Outcome::Resolved(Target::Builtin(DeclKind::Class)) => {
                vec![Atom::Builtin(name, Vec::new())]
            }
            Outcome::Unresolved(_)
            | Outcome::Resolved(
                Target::Builtin(_) | Target::BuiltinMember { .. } | Target::Outside(_),
            ) => vec![Atom::Ext(name, Vec::new())],
            Outcome::Resolved(Target::Entity(entity)) if entity.sites().len() == 1 => {
                self.alias_or_type(entity.sites()[0], &answer.outcome)
            }
            other => self
                .ty_of_outcome(other)
                .into_iter()
                .flat_map(instance)
                .collect(),
        }
    }

    /// A name that holds a type: `Alias = Foo | Bar` is read again as a type.
    fn alias_or_type(&self, id: DefId, outcome: &Outcome) -> Ty {
        let def = self.def(id);
        if let Some(written) = def.written() {
            if !written.bounds.is_empty() {
                return self.bound_ty(id.file(), &written.bounds);
            }
            let is_variable = def.kind() == Some(DeclKind::Variable);
            if is_variable && written.ty.is_none() && written.values.len() == 1 {
                return self.ty_of_annotation(id.file(), written.values[0], None);
            }
        }
        self.ty_of_outcome(outcome)
            .into_iter()
            .flat_map(instance)
            .collect()
    }

    /// A name that stands for a type with bounds: the union of the bounds.
    fn bound_ty(&self, file: FileId, bounds: &[Span]) -> Ty {
        let mut out = Ty::new();
        for bound in bounds {
            extend_unique(&mut out, self.ty_of_annotation(file, *bound, None));
        }
        out
    }

    /// The name is the type variable that the receiver of the method around `at` has as its
    /// written type, and the bound of the variable holds the class of `holder`: in the head of
    /// the method, the variable stands for the class of the receiver, as `Self` does.
    fn is_receiver_variable(&self, file: FileId, name: &str, at: Span, holder: &Atom) -> bool {
        let Atom::Inst(class, _) = holder else {
            return false;
        };
        let facts = self.facts(file);
        let method = facts
            .defs
            .iter()
            .filter(|d| d.kind() == Some(DeclKind::Function) && d.extent.contains(at))
            .filter(|d| {
                !d.decl()
                    .and_then(|d| d.body)
                    .is_some_and(|b| b.contains(at))
            })
            .min_by_key(|d| d.extent.len());
        let receiver_type = method
            .and_then(|m| facts.scope_of_extent(m.extent))
            .and_then(|scope| facts.index.parameters.get(&scope))
            .and_then(|params| {
                params
                    .iter()
                    .map(|p| facts.def(*p))
                    .find(|p| p.written().is_some_and(|w| w.receiver.is_some()))
            })
            .and_then(|p| p.written().and_then(|w| w.ty));
        if receiver_type.is_none_or(|ty| facts.name_at(ty) != Some(name)) {
            return false;
        }
        let Outcome::Resolved(Target::Entity(entity)) = self.plain(file, name, at.start).outcome
        else {
            return false;
        };
        let bounds: Vec<Span> = entity
            .sites()
            .iter()
            .filter_map(|s| self.def(*s).written())
            .flat_map(|w| w.bounds.iter().copied())
            .collect();
        let Ok(lineage) = self.lineage(*class) else {
            return false;
        };
        self.bound_ty(entity.sites()[0].file(), &bounds)
            .iter()
            .any(|a| matches!(a, Atom::Inst(c, _) if lineage.contains(c)))
    }

    /// The annotation names a type variable that a call or an instance fixes later: the bound is
    /// only a limit, so the annotation says nothing about the type. The variable of the receiver
    /// is no such name: it stands for the class of the receiver.
    pub(crate) fn names_open_variable(
        &self,
        file: FileId,
        span: Span,
        holder: Option<&Atom>,
    ) -> bool {
        let facts = self.facts(file);
        let first = facts.refs.partition_point(|r| r.span.start < span.start);
        facts.refs[first..]
            .iter()
            .take_while(|r| r.span.end <= span.end)
            .filter(|r| r.kind == RefKind::Plain)
            .any(|r| {
                let name = r.name.as_str();
                let is_param = facts
                    .type_params
                    .iter()
                    .any(|p| p.name == name && p.range.contains(r.span));
                is_param
                    || self.is_bounded_variable(file, name, r.span.start)
                        && !holder.is_some_and(|h| self.is_receiver_variable(file, name, r.span, h))
            })
    }

    /// The name is a variable that a bound limits.
    fn is_bounded_variable(&self, file: FileId, name: &str, at: u32) -> bool {
        match self.plain(file, name, at).outcome {
            Outcome::Resolved(Target::Entity(entity)) => entity
                .sites()
                .iter()
                .filter_map(|s| self.def(*s).written())
                .any(|w| !w.bounds.is_empty()),
            _ => false,
        }
    }

    /// A type parameter that the head of a function or a class writes stands for its bound.
    fn type_param_ty(&self, file: FileId, name: &str, at: Span) -> Option<Ty> {
        let param = self
            .facts(file)
            .type_params
            .iter()
            .filter(|p| p.name == name && p.range.contains(at))
            .min_by_key(|p| p.range.len())?;
        Some(self.ty_of_annotation(file, param.bound, None))
    }

    /// `Base[X, Y]`: a class of the project with arguments, a wrapper of the pack, or a name
    /// outside the project.
    fn generic_annotation(
        &self,
        file: FileId,
        head: Span,
        args: &[Span],
        holder: Option<Atom>,
    ) -> Ty {
        let types = &self.pack.types;
        let args = self.annotation_args(file, args, holder);
        let head_ty = self.ty_of_expr(file, head);
        if let [Atom::Class(class)] = head_ty.as_slice() {
            return vec![Atom::Inst(*class, args)];
        }
        let name = self.last_name(file, head);
        if let Some(spec) = types.wrappers.get(name.as_str()) {
            let out = pick(&args, *spec);
            return if out.is_empty() { unknown() } else { out };
        }
        if types.class_wrappers.contains(&name) {
            return args
                .concat()
                .into_iter()
                .map(|a| match a {
                    Atom::Inst(class, _) => Atom::Class(class),
                    builtin @ Atom::Builtin(..) => builtin,
                    _ => Atom::Unknown,
                })
                .collect();
        }
        match head_ty.as_slice() {
            [Atom::Builtin(class, _)] => vec![Atom::Builtin(class.clone(), args)],
            _ => vec![Atom::Ext(name, args)],
        }
    }

    /// The last name in a written expression, from the facts and never from the source text.
    pub(crate) fn last_name(&self, file: FileId, span: Span) -> String {
        let facts = self.facts(file);
        match facts.exprs.get(&span) {
            Some(Expr::Attr { member, .. }) => facts
                .name_at(*member)
                .map(str::to_owned)
                .unwrap_or_default(),
            Some(Expr::Index { head, .. }) => self.last_name(file, *head),
            Some(Expr::Wrap { head }) => self.last_name(file, *head),
            _ => facts.name_at(span).unwrap_or_default().to_owned(),
        }
    }
}

/// The type with each parameter that `bound` holds replaced by its argument.
fn substituted(ty: Ty, bound: &HashMap<DefId, Ty>) -> Ty {
    let all = |args: Vec<Ty>| -> Vec<Ty> {
        let each = args.into_iter();
        each.map(|arg| substituted(arg, bound)).collect()
    };
    let mut out = Ty::new();
    for atom in ty {
        match atom {
            Atom::Inst(id, args) => match bound.get(&id) {
                // A parameter with arguments of its own is not a thing that this follows.
                Some(value) if args.is_empty() => extend_unique(&mut out, value.iter().cloned()),
                Some(_) => extend_unique(&mut out, [Atom::Unknown]),
                None => extend_unique(&mut out, [Atom::Inst(id, all(args))]),
            },
            Atom::Ext(name, args) => extend_unique(&mut out, [Atom::Ext(name, all(args))]),
            Atom::Builtin(name, args) => extend_unique(&mut out, [Atom::Builtin(name, all(args))]),
            other => extend_unique(&mut out, [other]),
        }
    }
    out
}

/// The atom is a class of the project, an instance of one, or a module.
fn names_a_class(atom: &Atom) -> bool {
    matches!(
        atom,
        Atom::Inst(..) | Atom::Class(_) | Atom::Super(_) | Atom::Module(_)
    )
}

/// How many atoms the arguments of one written type hold, with the atoms inside them. A method
/// that returns `A[Self, Self]` doubles the type at each call. Larger arguments are unknown.
const MAX_ARGUMENT_ATOMS: usize = 64;

/// The atoms of the type, with the ones inside them, fit in `room`. Take their number from it.
fn fits(ty: &Ty, room: &mut usize) -> bool {
    ty.iter().all(|atom| atom_fits(atom, room))
}

fn atom_fits(atom: &Atom, room: &mut usize) -> bool {
    if *room == 0 {
        return false;
    }
    *room -= 1;
    match atom {
        Atom::Inst(_, args) | Atom::Ext(_, args) | Atom::Builtin(_, args) => {
            args.iter().all(|arg| fits(arg, room))
        }
        Atom::Func(_, Some(owner)) => atom_fits(owner, room),
        _ => true,
    }
}

/// How deep the arguments of a type nest in a cycle. A method that returns `A[Self]` adds a level
/// at each round, so a cycle through it would grow without end. A deeper argument is unknown.
const MAX_CYCLE_NESTING: usize = 6;

/// How many atoms the type of a member of a cycle can hold. Arguments that nest can give a cycle
/// more of them than a computer can hold.
const MAX_CYCLE_ATOMS: usize = 64;

/// The type that a member of a cycle holds, with the atoms that a new round gave. `None` when they are too many.
pub(crate) fn grown(held: &Ty, new: Ty) -> Option<Ty> {
    let mut out = held.clone();
    extend_unique(
        &mut out,
        new.into_iter().map(|a| flat(a, MAX_CYCLE_NESTING)),
    );
    (out.len() <= MAX_CYCLE_ATOMS).then_some(out)
}

/// The atom with at most `levels` levels of arguments.
fn flat(atom: Atom, levels: usize) -> Atom {
    let all = |args: Vec<Ty>| -> Vec<Ty> {
        args.into_iter()
            .map(|arg| {
                let mut out = Ty::new();
                match levels.checked_sub(1) {
                    Some(left) => extend_unique(&mut out, arg.into_iter().map(|a| flat(a, left))),
                    None if arg.is_empty() => {}
                    None => out = unknown(),
                }
                out
            })
            .collect()
    };
    match atom {
        Atom::Inst(class, args) => Atom::Inst(class, all(args)),
        Atom::Ext(name, args) => Atom::Ext(name, all(args)),
        Atom::Builtin(name, args) => Atom::Builtin(name, all(args)),
        Atom::Func(func, Some(owner)) => Atom::Func(func, Some(Box::new(flat(*owner, levels)))),
        other => other,
    }
}
