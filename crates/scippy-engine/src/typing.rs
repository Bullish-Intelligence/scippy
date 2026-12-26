//! The type layer, part one: the types that the code writes.
//!
//! The layer follows written facts only: annotations, declared return types, constructor
//! calls, declared bases, and tests that narrow a name. It never infers a return type from the body of a
//! function, never follows control flow, and never solves a type variable. A name with no
//! written type has the type `Unknown`, and every answer that depends on it stays unresolved.

use scippy_model::DeclKind;

use crate::capture::{Packing, Receiver};
use crate::facts::{Binding, Expr, RefKind, Written};
use crate::inventory::FileId;
use crate::order::Ancestor;
use crate::outcome::{DefId, Outcome, Outside, Reason, Target};
use crate::resolver::Resolver;
use crate::span::Span;
use crate::store::Cost;
use crate::tables::Pick;

/// What an expression can be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Atom {
    /// An instance of a class of the project, with the type arguments that the code wrote.
    Inst(DefId, Vec<Ty>),
    Class(DefId),
    /// A function, and the instance that it is bound to.
    Func(DefId, Option<Box<Atom>>),
    Module(FileId),
    /// A name outside the project, with the arguments that the code wrote.
    Ext(String, Vec<Ty>),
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
            Outcome::Resolved(Target::Builtin(_) | Target::Outside(_)) | Outcome::Unresolved(_) => {
                unknown()
            }
        }
    }

    /// The type of a name that several declarations bind. A written type wins.
    fn defs_ty(&self, ids: &[DefId]) -> Ty {
        let written: Vec<DefId> = ids
            .iter()
            .copied()
            .filter(|id| self.def(*id).written().is_some_and(|w| w.ty.is_some()))
            .collect();
        let used = if written.is_empty() { ids } else { &written };
        let mut out = Ty::new();
        for id in used {
            extend_unique(&mut out, self.def_ty(*id));
        }
        out
    }

    /// The type of a declaration. A name that depends on its own type has the least type that
    /// holds all of its sources: a cycle adds nothing.
    ///
    /// A read of a type that is in the middle of its computation gives what the cycle holds so
    /// far. The first type of a cycle, the root, computes the whole cycle again until no type of
    /// it grows. A cycle that does not end in `MAX_CYCLE_ROUNDS` rounds gets an unknown part. Then
    /// every type of the cycle is final. A type that read a type outside its cycle, before the root, is not final:
    /// the cycle of that type decides.
    pub fn def_ty(&self, id: DefId) -> Ty {
        if self.limit_hit() {
            return too_deep();
        }
        if let Some(known) = self.types.borrow_mut().read(id) {
            match known {
                Known::Done(ty, cost) => {
                    self.queries.charge(cost);
                    return ty;
                }
                Known::Open(ty) | Known::Computed(ty) => {
                    self.queries.charge(Cost::ONE);
                    return ty;
                }
            }
        }
        if !self.eval_begin() {
            return too_deep();
        }
        let ty = self.def_ty_inner(id);
        let cost = self.queries.finish_eval();
        if !self.limit_hit() && !cost.exceeds() {
            self.types.borrow_mut().set_last_cost(cost);
            self.queries.charge(cost);
            ty
        } else {
            self.queries.charge(cost);
            too_deep()
        }
    }

    fn def_ty_inner(&self, id: DefId) -> Ty {
        let Some((at, outer, mark)) = self.types.borrow_mut().open(id) else {
            return too_deep();
        };
        let ty = self.compute_def_ty(id);
        if self.limit_hit() {
            return too_deep();
        }
        let hits = self.types.borrow_mut().take_hits();
        let below: Vec<usize> = hits.iter().copied().filter(|h| *h < at).collect();
        if below.is_empty() && hits.contains(&at) {
            return self.settle_cycle(id, (at, mark), outer, ty);
        }
        self.types.borrow_mut().close(at, id, &ty, below, outer)
    }

    /// The type of the root of a cycle: compute the cycle again until no type of it grows.
    fn settle_cycle(&self, id: DefId, place: (usize, usize), outer: Vec<usize>, first: Ty) -> Ty {
        let (at, mark) = place;
        let saved = self.types.borrow_mut().begin_cycle(id, &first);
        for round in 0.. {
            if self.limit_hit() {
                return too_deep();
            }
            let before = self.types.borrow_mut().start_round();
            let ty = self.compute_def_ty(id);
            if self.limit_hit() {
                return too_deep();
            }
            let mut memo = self.types.borrow_mut();
            memo.take_hits();
            memo.grow(id, &ty);
            if memo.growth() == before {
                break;
            }
            // A recursive generic constructor can grow a type forever. The cycle stops with an
            // unknown part at the round bound, as the shipped evaluator did.
            if round >= MAX_CYCLE_ROUNDS {
                memo.grow(id, &unknown());
                break;
            }
        }
        self.types
            .borrow_mut()
            .end_cycle(at, id, (mark, saved), outer)
    }

    fn compute_def_ty(&self, id: DefId) -> Ty {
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
            if self.is_member(id) && self.names_open_variable(id.file(), ty, None) {
                return unknown();
            }
            return self.packed(written.packing, self.ty_of_annotation(id.file(), ty, None));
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
        let class = facts
            .scope(self.def(id).scope)
            .parent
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
            Packing::Positional => vec![Atom::Ext(names.positional.clone(), vec![element])],
            Packing::Keyword => {
                let keys = vec![Atom::Ext(names.keys.clone(), Vec::new())];
                vec![Atom::Ext(names.keyword.clone(), vec![keys, element])]
            }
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
            Expr::Call { .. } | Expr::Await { .. } => unknown(),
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
            Outcome::Unresolved(_) | Outcome::Resolved(Target::Builtin(_) | Target::Outside(_)) => {
                vec![Atom::Ext(name, Vec::new())]
            }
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
        let Ok(order) = self.class_order(*class) else {
            return false;
        };
        self.bound_ty(entity.sites()[0].file(), &bounds)
            .iter()
            .any(|a| matches!(a, Atom::Inst(c, _) if order.contains(&Ancestor::Class(*c))))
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
        let args: Vec<Ty> = args
            .iter()
            .map(|a| self.ty_of_annotation(file, *a, holder.clone()))
            .collect();
        let mut room = MAX_ARGUMENT_ATOMS;
        let args = if args.iter().all(|arg| fits(arg, &mut room)) {
            args
        } else {
            vec![unknown(); args.len()]
        };
        if let [Atom::Class(class)] = self.ty_of_expr(file, head).as_slice() {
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
                    _ => Atom::Unknown,
                })
                .collect();
        }
        vec![Atom::Ext(name, args)]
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
        Atom::Inst(_, args) | Atom::Ext(_, args) => args.iter().all(|arg| fits(arg, room)),
        Atom::Func(_, Some(owner)) => atom_fits(owner, room),
        _ => true,
    }
}

/// How often a cycle of types runs again. The atoms of a cycle can nest in each other, so a cycle
/// can grow without end: the work budget counts evaluations and does not see the size of a type.
const MAX_CYCLE_ROUNDS: u32 = 32;

/// A type in the middle of its computation.
struct Open {
    id: DefId,
}

/// The type of a member of a cycle, as one round of the cycle computed it.
struct Round {
    round: u64,
    /// The final types that the type read, before its own place.
    read: Vec<(usize, DefId)>,
}

/// What a read of the type memo found.
pub(crate) enum Known {
    Done(Ty, Cost),
    Open(Ty),
    Computed(Ty),
}

/// The types of the declarations that the engine knows, and the ones in the middle of their
/// computation.
#[derive(Default)]
pub(crate) struct TypeMemo {
    /// The final types.
    done: std::collections::HashMap<DefId, Ty>,
    /// The cost of each final type.
    costs: std::collections::HashMap<DefId, Cost>,
    /// The ids whose type the current `def_ty` just made final.
    last_done: Vec<DefId>,
    open: Vec<Open>,
    /// The places in `open` that the computation in progress has read.
    hits: Vec<usize>,
    /// What each type of a cycle holds so far. The root of the cycle makes them final.
    held: std::collections::HashMap<DefId, Ty>,
    /// The types of the cycles in progress, in the order that they first held something.
    members: Vec<DefId>,
    /// The types of a cycle that the round in progress has computed already.
    computed: std::collections::HashMap<DefId, Round>,
    round: u64,
    rounds: u64,
    /// Counts the growth of the types that a cycle holds.
    growth: u64,
}

impl TypeMemo {
    pub(crate) fn clear(&mut self) {
        self.done.clear();
        self.costs.clear();
        self.last_done.clear();
        self.open.clear();
        self.hits.clear();
        self.held.clear();
        self.members.clear();
        self.computed.clear();
        self.round = 0;
        self.rounds = 0;
        self.growth = 0;
    }

    fn mark_done(&mut self, id: DefId, ty: Ty) {
        self.done.insert(id, ty);
        self.last_done.push(id);
    }

    /// Give the types that the outermost `def_ty` just made final the cost of its evaluation.
    fn set_last_cost(&mut self, cost: Cost) {
        for id in self.last_done.drain(..) {
            self.costs.insert(id, cost);
        }
    }

    /// The final type, what a cycle holds for the type, or nothing when the type has to be
    /// computed. A read of an open type is a hit.
    fn read(&mut self, id: DefId) -> Option<Known> {
        if let Some(done) = self.done.get(&id) {
            let cost = self.costs.get(&id).copied().unwrap_or(Cost::ONE);
            return Some(Known::Done(done.clone(), cost));
        }
        if let Some(at) = self.open.iter().position(|open| open.id == id) {
            self.hit(at);
            return Some(Known::Open(self.held.get(&id).cloned().unwrap_or_default()));
        }
        let found = self.computed.get(&id).filter(|c| c.round == self.round)?;
        let places: Vec<usize> = found
            .read
            .iter()
            .filter(|(at, open)| self.open.get(*at).is_some_and(|o| o.id == *open))
            .map(|(at, _)| *at)
            .collect();
        places.into_iter().for_each(|at| self.hit(at));
        Some(Known::Computed(
            self.held.get(&id).cloned().unwrap_or_default(),
        ))
    }

    fn hit(&mut self, at: usize) {
        if !self.hits.contains(&at) {
            self.hits.push(at);
        }
    }

    /// Open the type of `id`. Return its place, the reads of the computation around it, and the
    /// place in the members from where its cycle can start.
    fn open(&mut self, id: DefId) -> Option<(usize, Vec<usize>, usize)> {
        if self.open.len() >= 2048 {
            return None;
        }
        self.open.push(Open { id });
        let hits = std::mem::take(&mut self.hits);
        Some((self.open.len() - 1, hits, self.members.len()))
    }

    /// The places that the computation read since the last call.
    fn take_hits(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.hits)
    }

    /// Add the type to what the cycle holds for `id`.
    fn grow(&mut self, id: DefId, ty: &Ty) {
        if !self.held.contains_key(&id) {
            self.members.push(id);
        }
        let held = self.held.entry(id).or_default();
        let before = held.len();
        extend_unique(held, ty.iter().cloned());
        self.growth += u64::from(held.len() > before);
    }

    fn growth(&self) -> u64 {
        self.growth
    }

    /// Close a type that is no root of a cycle. A type that read no open type is final. Any
    /// other type is part of a cycle: it holds what it computed, and the root computes it again.
    fn close(&mut self, at: usize, id: DefId, ty: &Ty, below: Vec<usize>, outer: Vec<usize>) -> Ty {
        let read: Vec<(usize, DefId)> = below.iter().map(|p| (*p, self.open[*p].id)).collect();
        self.open.truncate(at);
        self.hits = outer;
        if below.is_empty() {
            self.mark_done(id, ty.clone());
            return ty.clone();
        }
        self.grow(id, ty);
        let round = self.round;
        self.computed.insert(id, Round { round, read });
        below.into_iter().for_each(|p| self.hit(p));
        self.held[&id].clone()
    }

    /// The type `id` is the root of a cycle. Return the round around it.
    fn begin_cycle(&mut self, id: DefId, first: &Ty) -> u64 {
        self.grow(id, first);
        self.round
    }

    /// Start a round of the root. Return the growth before it.
    fn start_round(&mut self) -> u64 {
        self.rounds += 1;
        self.round = self.rounds;
        self.growth
    }

    /// The cycle holds what it can. Make its types final, and close the root.
    fn end_cycle(&mut self, at: usize, id: DefId, from: (usize, u64), outer: Vec<usize>) -> Ty {
        let (mark, round) = from;
        self.round = round;
        self.open.truncate(at);
        self.hits = outer;
        for member in self.members.split_off(mark.min(self.members.len())) {
            let mut ty = self.held.remove(&member).unwrap_or_default();
            if ty.is_empty() {
                ty = unknown();
            }
            self.computed.remove(&member);
            self.mark_done(member, ty);
        }
        self.done.get(&id).cloned().unwrap_or_else(unknown)
    }
}
