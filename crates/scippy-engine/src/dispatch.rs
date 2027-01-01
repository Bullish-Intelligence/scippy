//! What a call on a value reaches, for a pack with a module tree.
//!
//! The language tries the receiver of a method by value, then behind a reference, then behind a
//! mutable one, and at each step the methods of the type before those of its interfaces. The code
//! does not always say which of these a value is, and the engine does not see all code. A method
//! is the answer only when no other one can come first. Else there is none.

use std::collections::{HashMap, HashSet};

use scippy_model::DeclKind;

use crate::capture::SelfForm;
use crate::facts::{ANY, Expr, TYPES, VALUES};
use crate::inventory::FileId;
use crate::modules::{Block, Globs, Place, Spot, Wide};
use crate::outcome::{DefId, Entity};
use crate::resolver::Resolver;
use crate::span::Span;
use crate::typing::{Atom, Ty};

/// A method that a call can reach.
struct Method {
    id: DefId,
    /// How it takes its receiver, as the code around the call sees it.
    form: SelfForm,
    /// The interface that gives it.
    interface: Option<Place>,
}

impl Resolver<'_> {
    /// The declarations of the method that a call of `name` on a value of the type reaches. Empty
    /// when there is none, or when the code leaves open which one it is.
    pub(crate) fn method_of(
        &self,
        class: DefId,
        args: &[Ty],
        name: &str,
        from: Spot,
    ) -> Vec<DefId> {
        let entity = self.entity_of(class);
        let Some((own, traits)) = self.offered(&entity, args, name, from) else {
            return Vec::new();
        };
        let chosen = if own.is_empty() {
            self.of_interfaces(&entity, traits, from)
        } else {
            self.of_type(own, &traits)
        };
        // An implementation for every reference takes a value that is one, by value.
        let by_value = chosen.first().is_some_and(|m| m.form == SelfForm::Value);
        if by_value && self.wide_declares(&Wide::ByRef, name) {
            return Vec::new();
        }
        chosen.into_iter().map(|m| m.id).collect()
    }

    /// A method of the type itself: an interface method that takes the receiver another way can
    /// come first.
    fn of_type(&self, own: Vec<Method>, traits: &[Method]) -> Vec<Method> {
        let ids: Vec<DefId> = own.iter().map(|m| m.id).collect();
        let form = own[0].form;
        let earlier = |other: &Method| form == SelfForm::Other || other.form != form;
        if self.entities(&ids).len() != 1 || traits.iter().any(earlier) {
            return Vec::new();
        }
        own
    }

    /// A method of an interface. A macro can give the type a method of its own, which comes
    /// first. Of several interfaces, the one that the code of the call names counts.
    fn of_interfaces(&self, entity: &Entity, traits: Vec<Method>, from: Spot) -> Vec<Method> {
        let type_name = &self.def(entity.sites()[0]).name;
        if self.macro_reaches(type_name) {
            return Vec::new();
        }
        let one = |methods: &[Method]| {
            let ids: Vec<DefId> = methods.iter().map(|m| m.id).collect();
            self.entities(&ids).len() == 1
        };
        // An implementation for every type gives a method only beside those of the type.
        let mut methods: Vec<Method> = traits
            .into_iter()
            .filter(|m| m.interface.is_some())
            .collect();
        if !one(&methods) {
            methods.retain(|m| {
                let interface = m.interface.as_ref();
                interface.is_some_and(|i| self.in_scope(i, from))
            });
        }
        if one(&methods) { methods } else { Vec::new() }
    }

    /// The methods of the name that the type has: those of its own, and those of interfaces.
    /// `None` when an implementation for some instances of the type declares one, and the
    /// arguments of this value do not say whether it is one of them.
    fn offered(
        &self,
        entity: &Entity,
        args: &[Ty],
        name: &str,
        from: Spot,
    ) -> Option<(Vec<Method>, Vec<Method>)> {
        let mut own = self.methods(self.own_parts(entity, name, VALUES), SelfForm::Value, None);
        let mut traits = Vec::new();
        // The interfaces whose default methods the type has, and those whose method it writes.
        let mut given: Vec<(Place, bool)> = Vec::new();
        let mut written: Vec<Place> = Vec::new();
        for id in entity.sites() {
            let bounds = self.def(*id).written().map(|w| w.bounds.as_slice());
            let bounds = bounds.unwrap_or(&[]).iter();
            given.extend(bounds.map(|b| (self.place_at(id.file, *b), false)));
        }
        let mut seen = HashSet::new();
        for block in entity.sites().iter().flat_map(|id| self.blocks_of(*id)) {
            if !seen.insert((block.file, block.body)) {
                continue;
            }
            let applies = self.applies(block, args);
            let interface = block.interface.map(|w| self.place_at(block.file, w));
            let unseen = interface
                .as_ref()
                .is_some_and(|i| !self.can_be_in_scope(i, from));
            if applies == Some(false) || unseen {
                continue;
            }
            if applies.is_none() {
                if !self.block_offers(block, name).is_empty() {
                    return None;
                }
                continue;
            }
            let mut found = self.parts_of_scope(block.file, block.body, name, VALUES);
            let by_ref = self.is_by_ref(block);
            match interface {
                None => {
                    if !self.sees_private(from, (block.file, block.body)) {
                        found.retain(|id| self.def(*id).public);
                    }
                    own.extend(self.methods(found, SelfForm::Value, None));
                }
                Some(interface) => {
                    if found.is_empty() {
                        given.push((interface, by_ref));
                    } else {
                        written.push(interface.clone());
                        let form = if by_ref {
                            SelfForm::Other
                        } else {
                            SelfForm::Value
                        };
                        traits.extend(self.methods(found, form, Some(interface)));
                    }
                }
            }
        }
        let mut visited: HashSet<DefId> = entity.sites().iter().copied().collect();
        while let Some((place, by_ref)) = given.pop() {
            let Place::Type(interface) = &place else {
                continue;
            };
            for id in interface.sites() {
                if visited.insert(*id) {
                    let bounds = self.def(*id).written().map(|w| w.bounds.as_slice());
                    let bounds = bounds.unwrap_or(&[]).iter();
                    given.extend(bounds.map(|b| (self.place_at(id.file, *b), by_ref)));
                }
            }
            if !written.contains(&place) {
                let form = if by_ref {
                    SelfForm::Other
                } else {
                    SelfForm::Value
                };
                // An implementation for every type that writes the method is the one of this type.
                // Code that knows only a trait of the value calls the method of the trait.
                let kind = self.def(entity.sites()[0]).kind();
                let abstracted =
                    matches!(kind, Some(DeclKind::Interface | DeclKind::TypeParameter));
                let mut found = Vec::new();
                if !abstracted {
                    found = self.written_for_every_type(&place, name);
                }
                if found.is_empty() {
                    found = self.own_parts(interface, name, VALUES);
                }
                traits.extend(self.methods(found, form, Some(place.clone())));
            }
        }
        for block in self.wide_blocks(&Wide::Any) {
            if block.interface.is_some_and(|w| {
                let interface = self.place_at(block.file, w);
                traits
                    .iter()
                    .any(|m| m.interface.as_ref() == Some(&interface))
            }) {
                continue;
            }
            let interface = block.interface.map(|w| self.place_at(block.file, w));
            if interface.is_some_and(|i| !self.can_be_in_scope(&i, from)) {
                continue;
            }
            let found = self.block_offers(block, name);
            traits.extend(self.methods(found, SelfForm::Value, None));
        }
        Some((own, traits))
    }

    /// Code calls a method of an interface only where the interface is in scope. One of the
    /// project can be there only if the file of the call writes its name, or a star import
    /// stands around the call.
    fn can_be_in_scope(&self, interface: &Place, (file, at): Spot) -> bool {
        let Place::Type(entity) = interface else {
            return true;
        };
        if self.writes_name_of(file, entity.sites()[0]) {
            return true;
        }
        let facts = self.facts(file);
        let around: Vec<_> = facts.scope_chain(facts.scopes.span_at(at)).collect();
        let mut globs = facts.globs.iter();
        globs.any(|g| around.contains(&facts.scopes.span_at(g.whole.start)))
    }

    /// The declarations that are methods: they take a receiver. `form` is `Other` when the block
    /// that holds them is for a reference to the type.
    fn methods(&self, ids: Vec<DefId>, form: SelfForm, interface: Option<Place>) -> Vec<Method> {
        ids.into_iter()
            .filter_map(|id| {
                let takes = self.def(id).written().and_then(|w| w.takes)?;
                Some(Method {
                    id,
                    form: if form == SelfForm::Other { form } else { takes },
                    interface: interface.clone(),
                })
            })
            .collect()
    }

    /// The declarations of the name in the implementations of the interface for every type.
    fn written_for_every_type(&self, interface: &Place, name: &str) -> Vec<DefId> {
        let blocks = self.wide_blocks(&Wide::Any).filter(|b| {
            b.interface
                .is_some_and(|w| self.place_at(b.file, w) == *interface)
        });
        blocks
            .flat_map(|b| self.parts_of_scope(b.file, b.body, name, VALUES))
            .collect()
    }

    /// What a block gives under the name: its own declarations, else the defaults of the
    /// interface that it implements.
    fn block_offers(&self, block: &Block, name: &str) -> Vec<DefId> {
        let found = self.parts_of_scope(block.file, block.body, name, VALUES);
        match block.interface {
            Some(written) if found.is_empty() => match self.place_at(block.file, written) {
                Place::Type(interface) => self.own_parts(&interface, name, VALUES),
                _ => found,
            },
            _ => found,
        }
    }

    /// An implementation of the given kind declares the name.
    pub(crate) fn wide_declares(&self, kind: &Wide, name: &str) -> bool {
        let mut blocks = self.wide_blocks(kind);
        blocks.any(|b| !self.block_offers(b, name).is_empty())
    }

    /// The head of the block names a reference to the type, or another form of it.
    fn is_by_ref(&self, block: &Block) -> bool {
        let exprs = &self.facts(block.file).exprs;
        matches!(exprs.get(&block.ty), Some(Expr::Wrap { .. }))
    }

    /// The interface is visible by its name where the call stands.
    fn in_scope(&self, interface: &Place, (file, at): Spot) -> bool {
        let name = match interface {
            Place::Type(entity) => self.def(entity.sites()[0]).name.clone(),
            Place::Outside(path, _) => path.last().cloned().unwrap_or_default(),
            _ => return false,
        };
        let found = self.lexical(file, &name, at, TYPES, None, Globs::Follow);
        self.place_of(&found) == *interface
    }

    /// Whether a block for some arguments of a type is for a value with these. `None`: the code
    /// does not say.
    fn applies(&self, block: &Block, args: &[Ty]) -> Option<bool> {
        let head = self.ty_of_annotation(block.file, block.ty, None);
        let wanted = match head.as_slice() {
            [Atom::Inst(_, wanted) | Atom::Ext(_, wanted)] => wanted.as_slice(),
            _ => &[],
        };
        let mut bound = HashMap::new();
        self.all_match(wanted, args, &mut bound)
    }

    /// `bound` holds what each parameter of the head took: a head such as `S<T, T>` is for the
    /// values whose two arguments are one type.
    fn all_match(
        &self,
        wanted: &[Ty],
        given: &[Ty],
        bound: &mut HashMap<DefId, Option<Ty>>,
    ) -> Option<bool> {
        let mut known = Some(true);
        for (i, one) in wanted.iter().enumerate() {
            match self.matches(one, given.get(i), bound) {
                Some(false) => return Some(false),
                None => known = None,
                Some(true) => {}
            }
        }
        known
    }

    fn matches(
        &self,
        wanted: &Ty,
        given: Option<&Ty>,
        bound: &mut HashMap<DefId, Option<Ty>>,
    ) -> Option<bool> {
        let parameter = |d: &DefId| self.def(*d).kind() == Some(DeclKind::TypeParameter);
        if let [Atom::Inst(p, _)] = wanted.as_slice()
            && parameter(p)
        {
            let known = given.filter(|ty| is_known(ty)).cloned();
            return match bound.get(p) {
                None => {
                    bound.insert(*p, known);
                    Some(true)
                }
                Some(first) => Some(first.as_ref()? == &known?),
            };
        }
        match (wanted.as_slice(), given?.as_slice()) {
            ([Atom::Inst(..) | Atom::Ext(..)], [Atom::Inst(p, _)]) if parameter(p) => None,
            ([Atom::Inst(a, x)], [Atom::Inst(b, y)]) if a == b => self.all_match(x, y, bound),
            ([Atom::Ext(a, x)], [Atom::Ext(b, y)]) if a == b => self.all_match(x, y, bound),
            ([Atom::Inst(..) | Atom::Ext(..)], [Atom::Inst(..) | Atom::Ext(..)]) => Some(false),
            _ => None,
        }
    }

    /// The type of `self` in the code at `at`, with the arguments that the head of its block writes.
    pub(crate) fn self_ty(&self, file: FileId, at: u32) -> Ty {
        let facts = self.facts(file);
        for scope in facts.scope_chain(facts.scopes.span_at(at)) {
            if let Some(i) = facts.index.extension_of.get(&scope) {
                let extension = &facts.extensions[*i];
                if !extension.ty.holds(at) {
                    return self.ty_of_annotation(file, extension.ty, None);
                }
            }
        }
        let around = self.type_around(file, at);
        around.map_or_else(crate::typing::unknown, |t| vec![Atom::Inst(t, Vec::new())])
    }

    /// The declaration can stand for another one in another build: a module around it is declared
    /// twice, and the other one does not declare the next name of the path itself. Or the scope of
    /// the declaration also imports its name.
    pub(crate) fn has_other_twin(&self, id: DefId) -> bool {
        let def = self.def(id);
        let facts = self.facts(id.file);
        let imported = facts.defs_named(&def.name).iter().any(|other| {
            let other = facts.def(*other);
            other.scope == def.scope && other.decl().is_none() && other.namespace == def.namespace
        });
        if imported {
            return true;
        }
        // Only a name of a module can be found through the module.
        if self.module_of_scope(id.file, def.scope).1 != def.scope {
            return false;
        }
        let mut next = def.name.clone();
        let mut module = self.module_of_scope(id.file, def.scope);
        let mut seen = HashSet::new();
        while let Some(declared_by) = self.declaration_of_module(module) {
            if !seen.insert(declared_by) {
                break;
            }
            let declaring = self.facts(declared_by.file);
            let one = declaring.def(declared_by.local);
            let others = declaring.defs_named(&one.name).iter().filter(|other| {
                let other_def = declaring.def(**other);
                **other != declared_by.local
                    && other_def.scope == one.scope
                    && other_def.namespace == one.namespace
            });
            for other in others {
                let twin = DefId {
                    file: declared_by.file,
                    local: *other,
                };
                if !self.module_declares(twin, &next) {
                    return true;
                }
            }
            next = one.name.clone();
            module = self.module_of_scope(declared_by.file, one.scope);
        }
        false
    }

    /// The module that the declaration declares writes a declaration of the name.
    fn module_declares(&self, module: DefId, name: &str) -> bool {
        let Some(module) = self.module_declared_by(module) else {
            return false;
        };
        let facts = self.facts(module.0);
        self.names_in(module, name, ANY)
            .iter()
            .any(|id| facts.def(*id).decl().is_some())
    }

    /// Code that a macro can change names the type.
    fn macro_reaches(&self, name: &str) -> bool {
        self.reached_by_macros().contains(name)
    }

    /// A macro between the two places of the file takes the name: it can bind it again.
    pub(crate) fn macro_takes(&self, file: FileId, name: &str, from: u32, to: u32) -> bool {
        let reached = &self.facts(file).macro_reach;
        let first = reached.partition_point(|s| s.start < from);
        let between = reached[first..].iter().take_while(|s| s.start < to);
        between
            .filter(|s| s.end <= to)
            .any(|s| self.words_in(file, *s).any(|w| w == name))
    }

    /// A macro can declare another type under the name that stands at `span` for the
    /// declaration: it takes the name in a scope around `span` that does not bind the name itself.
    pub(crate) fn a_macro_declares(&self, file: FileId, span: Span, id: DefId) -> bool {
        let name = &self.def(id).name;
        if self.file(file).slice(span) != name.as_str() {
            return false;
        }
        let facts = self.facts(file);
        let mut around = facts.scope_chain(facts.scopes.span_at(span.start));
        around.any(|scope| {
            let mut own = facts.defs_named(name).iter();
            if own.any(|d| facts.def(*d).scope == scope) {
                return false;
            }
            facts
                .macro_reach
                .iter()
                .filter(|s| facts.scopes.span_at(s.start) == scope)
                .any(|s| self.words_in(file, *s).any(|w| w == name))
        })
    }

    /// The words of the code at `span`.
    pub(crate) fn words_in(&self, file: FileId, span: Span) -> impl Iterator<Item = &str> {
        let text = self.file(file).slice(span);
        text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
    }
}

/// The code says what each part of the type is.
fn is_known(ty: &Ty) -> bool {
    !ty.is_empty()
        && ty.iter().all(|atom| match atom {
            Atom::Inst(_, args) | Atom::Ext(_, args) | Atom::Builtin(_, args) => {
                args.iter().all(is_known)
            }
            Atom::Unknown | Atom::TooDeep => false,
            _ => true,
        })
}
