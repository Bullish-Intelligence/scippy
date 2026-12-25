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
use crate::tables::Pick;

/// How deep the type layer follows written types, such as an alias that names an alias.
pub(crate) const MAX_TYPE_DEPTH: u32 = 40;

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
    pub fn ty_of_outcome(&self, outcome: &Outcome, depth: u32) -> Ty {
        match outcome {
            Outcome::Resolved(Target::Entity(entity)) => self.defs_ty(entity.sites(), depth),
            Outcome::Resolved(Target::Module(file)) => vec![Atom::Module(*file)],
            Outcome::Ambiguous(candidates) => {
                let sites: Vec<DefId> = candidates
                    .iter()
                    .flat_map(|e| e.sites().iter().copied())
                    .collect();
                self.defs_ty(&sites, depth)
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
    fn defs_ty(&self, ids: &[DefId], depth: u32) -> Ty {
        let written: Vec<DefId> = ids
            .iter()
            .copied()
            .filter(|id| self.def(*id).written().is_some_and(|w| w.ty.is_some()))
            .collect();
        let used = if written.is_empty() { ids } else { &written };
        let mut out = Ty::new();
        for id in used {
            extend_unique(&mut out, self.def_ty(*id, depth + 1));
        }
        out
    }

    /// The type of a declaration. A name that depends on its own type has the least type that
    /// holds all of its sources: a cycle adds nothing. A read of a type that is in the middle of
    /// its computation gives what the computation holds so far, and the computation runs again
    /// until it adds nothing more. It stops, because the type only grows from a finite set of
    /// atoms. A type that does not stop in time gets an unknown part.
    pub fn def_ty(&self, id: DefId, depth: u32) -> Ty {
        if depth > MAX_TYPE_DEPTH {
            return too_deep();
        }
        if let Some(known) = self.types.borrow_mut().read(id) {
            return known;
        }
        let (at, outer) = self.types.borrow_mut().open(id);
        let (mut below, mut rounds, mut cycled) = (Vec::new(), 0, false);
        let mut ty: Ty;
        loop {
            ty = self.compute_def_ty(id, depth);
            let hits = self.types.borrow_mut().take_hits();
            below.extend(hits.iter().copied().filter(|h| *h < at));
            if !hits.contains(&at) {
                break;
            }
            cycled = true;
            rounds += 1;
            if !self.types.borrow_mut().grow(at, &ty) {
                break;
            }
            if rounds > MAX_CYCLE_ROUNDS {
                self.types.borrow_mut().grow(at, &unknown());
                break;
            }
        }
        if cycled {
            ty = self.types.borrow().held(at);
            if ty.is_empty() {
                ty = unknown();
            }
        }
        self.types.borrow_mut().close(at, id, &ty, below, outer);
        ty
    }

    fn compute_def_ty(&self, id: DefId, depth: u32) -> Ty {
        let def = self.def(id);
        let written = match &def.binding {
            Binding::Imported(_) => return self.ty_of_outcome(&self.follow(id), depth),
            Binding::Declared(decl) => &decl.written,
        };
        if self.is_callable(id) {
            return vec![Atom::Func(id, None)];
        }
        if self.member_scope(id).is_some() {
            return vec![Atom::Class(id)];
        }
        if let Some(receiver) = written.receiver {
            return self.receiver_ty(id, receiver, written.ty, depth);
        }
        if let Some(ty) = written.ty {
            if self.is_member(id) && self.names_open_variable(id.file(), ty, None, depth) {
                return unknown();
            }
            return self.packed(
                written.packing,
                self.ty_of_annotation(id.file(), ty, None, depth + 1),
            );
        }
        self.ty_of_assignment(id, written, depth)
    }

    /// The declaration lies in the body of a class: other code reads it through an instance.
    fn is_member(&self, id: DefId) -> bool {
        self.facts(id.file()).scope(self.def(id).scope).members
    }

    /// The first parameter of a method holds the instance, or the class. A type that the code
    /// writes on the parameter wins, when it names a class of the project. A written type that
    /// names nothing the engine knows, such as a type variable with no bound, says nothing.
    fn receiver_ty(&self, id: DefId, receiver: Receiver, written: Option<Span>, depth: u32) -> Ty {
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
            let ty = self.ty_of_annotation(id.file(), span, Some(instance.clone()), depth + 1);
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
    fn ty_of_assignment(&self, id: DefId, written: &Written, depth: u32) -> Ty {
        let file = id.file();
        if !written.values.is_empty() {
            let mut out = Ty::new();
            for &value in &written.values {
                let ty = self.ty_of_expr(file, value, depth + 1);
                extend_unique(&mut out, self.element_of(ty, written.element));
            }
            return out;
        }
        if let Some(iter) = written.iter {
            let elements = self.iter_elem(&self.ty_of_expr(file, iter, depth + 1), depth + 1);
            return self.element_of(elements, written.element);
        }
        if let Some(enter) = written.enter {
            return self.enter_ty(&self.ty_of_expr(file, enter, depth + 1), depth + 1);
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
    pub fn ty_of_annotation(
        &self,
        file: FileId,
        span: Span,
        holder: Option<Atom>,
        depth: u32,
    ) -> Ty {
        if depth > MAX_TYPE_DEPTH {
            return unknown();
        }
        let Some(expr) = self.facts(file).exprs.get(&span) else {
            return self.annotation_name(file, span, holder, depth);
        };
        match expr {
            Expr::Wrap { head } => self.ty_of_annotation(file, *head, holder, depth + 1),
            Expr::None => vec![Atom::None],
            Expr::Union(args) | Expr::Tuple(args) => {
                let mut out = Ty::new();
                for arg in args {
                    extend_unique(
                        &mut out,
                        self.ty_of_annotation(file, *arg, holder.clone(), depth + 1),
                    );
                }
                out
            }
            Expr::Str(text) => self.forward_reference(file, span, text, holder, depth),
            Expr::Index { head, args } => self.generic_annotation(file, *head, args, holder, depth),
            Expr::Attr { .. } => {
                let ty = self.ty_of_expr(file, span, depth + 1);
                if ty.iter().all(|a| matches!(a, Atom::Unknown)) {
                    let last = self.text(file, span).rsplit('.').next().unwrap_or("");
                    return vec![Atom::Ext(last.to_owned(), Vec::new())];
                }
                ty.into_iter().flat_map(instance).collect()
            }
            Expr::Call { .. } | Expr::Await { .. } => unknown(),
        }
    }

    /// A plain name in an annotation.
    fn annotation_name(&self, file: FileId, span: Span, holder: Option<Atom>, depth: u32) -> Ty {
        if self.facts(file).ref_at(span).is_none() {
            return unknown();
        }
        let name = self.text(file, span);
        let types = &self.pack.types;
        if let (true, Some(holder)) = (types.self_names.iter().any(|s| s == name), &holder) {
            return vec![holder.clone()];
        }
        if let Some(holder) =
            holder.filter(|h| self.is_receiver_variable(file, name, span, h, depth))
        {
            return vec![holder];
        }
        if let Some(ty) = self.type_param_ty(file, name, span, depth) {
            return ty;
        }
        let answer = self.plain(file, name, span.start);
        match &answer.outcome {
            Outcome::Unresolved(_) | Outcome::Resolved(Target::Builtin(_) | Target::Outside(_)) => {
                vec![Atom::Ext(name.to_owned(), Vec::new())]
            }
            Outcome::Resolved(Target::Entity(entity)) if entity.sites().len() == 1 => {
                self.alias_or_type(entity.sites()[0], &answer.outcome, depth)
            }
            other => self
                .ty_of_outcome(other, depth)
                .into_iter()
                .flat_map(instance)
                .collect(),
        }
    }

    /// A name that holds a type: `Alias = Foo | Bar` is read again as a type.
    fn alias_or_type(&self, id: DefId, outcome: &Outcome, depth: u32) -> Ty {
        let def = self.def(id);
        if let Some(written) = def.written() {
            if !written.bounds.is_empty() {
                return self.bound_ty(id.file(), &written.bounds, depth);
            }
            let is_variable = def.kind() == Some(DeclKind::Variable);
            if is_variable && written.ty.is_none() && written.values.len() == 1 {
                return self.ty_of_annotation(id.file(), written.values[0], None, depth + 1);
            }
        }
        self.ty_of_outcome(outcome, depth)
            .into_iter()
            .flat_map(instance)
            .collect()
    }

    /// A name that stands for a type with bounds: the union of the bounds.
    fn bound_ty(&self, file: FileId, bounds: &[Span], depth: u32) -> Ty {
        let mut out = Ty::new();
        for bound in bounds {
            extend_unique(
                &mut out,
                self.ty_of_annotation(file, *bound, None, depth + 1),
            );
        }
        out
    }

    /// A forward reference: `"Foo"`, `"a.Foo | None"`.
    fn forward_reference(
        &self,
        file: FileId,
        at: Span,
        text: &str,
        holder: Option<Atom>,
        depth: u32,
    ) -> Ty {
        let types = &self.pack.types;
        let mut out = Ty::new();
        for part in text.split('|').map(str::trim) {
            let part_ty = if part == "None" {
                vec![Atom::None]
            } else if let (true, Some(holder)) =
                (types.self_names.iter().any(|s| s == part), &holder)
            {
                vec![holder.clone()]
            } else if !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
            {
                self.dotted_name(file, at, part, depth)
            } else {
                unknown()
            };
            extend_unique(&mut out, part_ty);
        }
        out
    }

    /// The name is the type variable that the receiver of the method around `at` has as its
    /// written type, and the bound of the variable holds the class of `holder`: in the head of
    /// the method, the variable stands for the class of the receiver, as `Self` does.
    fn is_receiver_variable(
        &self,
        file: FileId,
        name: &str,
        at: Span,
        holder: &Atom,
        depth: u32,
    ) -> bool {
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
        if receiver_type.is_none_or(|ty| self.text(file, ty) != name) {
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
        let Ok(order) = self.class_order(*class, depth) else {
            return false;
        };
        self.bound_ty(entity.sites()[0].file(), &bounds, depth)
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
        depth: u32,
    ) -> bool {
        let facts = self.facts(file);
        let first = facts.refs.partition_point(|r| r.span.start < span.start);
        facts.refs[first..]
            .iter()
            .take_while(|r| r.span.end <= span.end)
            .filter(|r| r.kind == RefKind::Plain)
            .any(|r| {
                let name = self.text(file, r.span);
                let is_param = facts
                    .type_params
                    .iter()
                    .any(|p| p.name == name && p.range.contains(r.span));
                is_param
                    || self.is_bounded_variable(file, name, r.span.start)
                        && !holder.is_some_and(|h| {
                            self.is_receiver_variable(file, name, r.span, h, depth)
                        })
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
    fn type_param_ty(&self, file: FileId, name: &str, at: Span, depth: u32) -> Option<Ty> {
        let param = self
            .facts(file)
            .type_params
            .iter()
            .filter(|p| p.name == name && p.range.contains(at))
            .min_by_key(|p| p.range.len())?;
        Some(self.ty_of_annotation(file, param.bound, None, depth + 1))
    }

    fn dotted_name(&self, file: FileId, at: Span, text: &str, depth: u32) -> Ty {
        let mut segments = text.split('.');
        let first = segments.next().unwrap_or("");
        if let (None, Some(ty)) = (text.find('.'), self.type_param_ty(file, first, at, depth)) {
            return ty;
        }
        let answer = self.plain(file, first, at.start);
        let mut ty = match &answer.outcome {
            Outcome::Unresolved(_) | Outcome::Resolved(Target::Builtin(_) | Target::Outside(_)) => {
                vec![Atom::Ext(first.to_owned(), Vec::new())]
            }
            other => self.ty_of_outcome(other, depth),
        };
        for segment in segments {
            ty = self.member_ty(file, &ty, segment, depth + 1);
        }
        ty.into_iter().flat_map(instance).collect()
    }

    /// `Base[X, Y]`: a class of the project with arguments, a wrapper of the pack, or a name
    /// outside the project.
    fn generic_annotation(
        &self,
        file: FileId,
        head: Span,
        args: &[Span],
        holder: Option<Atom>,
        depth: u32,
    ) -> Ty {
        let types = &self.pack.types;
        let args: Vec<Ty> = args
            .iter()
            .map(|a| self.ty_of_annotation(file, *a, holder.clone(), depth + 1))
            .collect();
        if let [Atom::Class(class)] = self.ty_of_expr(file, head, depth + 1).as_slice() {
            return vec![Atom::Inst(*class, args)];
        }
        let name = self.text(file, head).rsplit('.').next().unwrap_or("");
        if let Some(spec) = types.wrappers.get(name) {
            let out = pick(&args, *spec);
            return if out.is_empty() { unknown() } else { out };
        }
        if types.class_wrappers.iter().any(|w| w == name) {
            return args
                .concat()
                .into_iter()
                .map(|a| match a {
                    Atom::Inst(class, _) => Atom::Class(class),
                    _ => Atom::Unknown,
                })
                .collect();
        }
        vec![Atom::Ext(name.to_owned(), args)]
    }
}

/// The atom is a class of the project, an instance of one, or a module.
fn names_a_class(atom: &Atom) -> bool {
    matches!(
        atom,
        Atom::Inst(..) | Atom::Class(_) | Atom::Super(_) | Atom::Module(_)
    )
}

/// How often a type that depends on itself runs again.
const MAX_CYCLE_ROUNDS: u32 = 32;

/// The types of the declarations that the engine knows, and the ones in the middle of their
/// computation. A type that was computed while an outer one was still open can lack a part of
/// that outer type, so it is not kept: only a type that read no open type is final.
#[derive(Default)]
pub(crate) struct TypeMemo {
    done: std::collections::HashMap<DefId, Ty>,
    /// The declarations in the middle of their type, from the first to the last, with the type
    /// that they hold so far.
    open: Vec<(DefId, Ty)>,
    /// The places in `open` that the computation in progress has read.
    hits: Vec<usize>,
}

impl TypeMemo {
    /// The final type, or what an open type holds so far. A read of an open type is a hit.
    fn read(&mut self, id: DefId) -> Option<Ty> {
        if let Some(done) = self.done.get(&id) {
            return Some(done.clone());
        }
        let at = self.open.iter().position(|(open, _)| *open == id)?;
        self.hit(at);
        Some(self.open[at].1.clone())
    }

    fn hit(&mut self, at: usize) {
        if !self.hits.contains(&at) {
            self.hits.push(at);
        }
    }

    /// Open the type of `id`. Return its place, and the reads of the computation around it.
    fn open(&mut self, id: DefId) -> (usize, Vec<usize>) {
        self.open.push((id, Ty::new()));
        (self.open.len() - 1, std::mem::take(&mut self.hits))
    }

    /// The places that the last round read.
    fn take_hits(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.hits)
    }

    /// Add the type to what the open type holds. Return whether it grew.
    fn grow(&mut self, at: usize, ty: &Ty) -> bool {
        let before = self.open[at].1.len();
        extend_unique(&mut self.open[at].1, ty.iter().cloned());
        self.open[at].1.len() > before
    }

    fn held(&self, at: usize) -> Ty {
        self.open[at].1.clone()
    }

    /// Close the type at `at`. `below` holds the places before it that it read: with none, the
    /// type is final. Otherwise it is not kept, and the type around it computes it again.
    fn close(&mut self, at: usize, id: DefId, ty: &Ty, below: Vec<usize>, outer: Vec<usize>) {
        self.open.truncate(at);
        if below.is_empty() {
            self.done.insert(id, ty.clone());
        }
        self.hits = outer;
        for place in below {
            self.hit(place);
        }
    }
}
