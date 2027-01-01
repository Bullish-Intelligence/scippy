//! Values that the code takes apart: the names that a pattern, a loop, or a closure binds, and
//! the methods of standard types that the table of the pack lists.
//!
//! The pack says by path which types are standard ones, what a loop over them yields, what their
//! methods give, and what the parameters of the closures that they take are. Nothing else is
//! known about a type outside the project, and a type of the project with the same name is its
//! own type.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::facts::{FIELDS, Pattern, Source, Step};
use crate::inventory::FileId;
use crate::modules::Wide;
use crate::outcome::{Entity, Outcome, Reason, Target};
use crate::resolver::Resolver;
use crate::span::Span;
use crate::typing::{Atom, Ty, unknown, unknown_after};

/// One group of `[[types.standard]]`: types that behave alike.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawStandard {
    types: Vec<String>,
    element: Option<String>,
    #[serde(default)]
    gives: BTreeMap<String, String>,
    #[serde(default)]
    takes: BTreeMap<String, Vec<String>>,
}

/// A type that the table makes from the arguments of the receiver.
#[derive(Clone, Debug)]
pub(crate) enum Form {
    /// An argument of the type of the receiver.
    Argument(usize),
    /// The type of the receiver.
    Receiver,
    Unknown,
    /// The type at a path, with its arguments.
    Of(String, Vec<Form>),
}

/// What the table says about one standard type.
#[derive(Clone, Debug, Default)]
pub struct Standard {
    element: Option<Form>,
    gives: BTreeMap<String, Form>,
    /// The parameters of a closure that a method takes, in their order.
    takes: BTreeMap<String, Vec<Form>>,
}

/// The table by the path of each type. `names` are the short names that a form can use.
pub(crate) fn standard(
    raw: Vec<RawStandard>,
    names: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Standard>, String> {
    let mut out: BTreeMap<String, Standard> = BTreeMap::new();
    for group in raw {
        let form = |text: &str| {
            let mut rest = text;
            let form = parse(&mut rest, names);
            form.filter(|_| rest.trim().is_empty())
                .ok_or_else(|| format!("`{text}` is no form of a type"))
        };
        for path in &group.types {
            // A type can stand in several groups: each one adds what it knows.
            let known = out.entry(path.clone()).or_default();
            if let Some(element) = &group.element {
                known.element = Some(form(element)?);
            }
            for (method, gives) in &group.gives {
                known.gives.insert(method.clone(), form(gives)?);
            }
            for (method, takes) in &group.takes {
                let takes = takes.iter().map(|t| form(t)).collect::<Result<_, _>>()?;
                known.takes.insert(method.clone(), takes);
            }
        }
    }
    Ok(out)
}

/// `0`, `self`, `_`, a name, or a name with forms in parentheses.
fn parse(text: &mut &str, names: &BTreeMap<String, String>) -> Option<Form> {
    *text = text.trim_start();
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    *text = rest;
    if let Ok(n) = word.parse() {
        return Some(Form::Argument(n));
    }
    match word {
        "" => return None,
        "self" => return Some(Form::Receiver),
        "_" => return Some(Form::Unknown),
        _ => {}
    }
    let path = names.get(word).map_or(word, String::as_str).to_owned();
    let mut args = Vec::new();
    if let Some(rest) = text.strip_prefix('(') {
        *text = rest;
        loop {
            args.push(parse(text, names)?);
            *text = text.trim_start();
            if let Some(rest) = text.strip_prefix(',') {
                *text = rest;
            } else {
                *text = text.strip_prefix(')')?;
                break;
            }
        }
    }
    Some(Form::Of(path, args))
}

fn made(form: &Form, receiver: &Atom, args: &[Ty]) -> Ty {
    match form {
        Form::Argument(n) => args.get(*n).cloned().unwrap_or_else(unknown),
        Form::Receiver => vec![receiver.clone()],
        Form::Unknown => unknown(),
        Form::Of(path, forms) => {
            let args = forms.iter().map(|f| made(f, receiver, args)).collect();
            vec![Atom::Ext(path.clone(), args)]
        }
    }
}

/// The type that a slice is written as.
const SLICE: &str = "slice";

impl Resolver<'_> {
    /// A range takes a part of a value of the type, and not one element.
    pub(crate) fn can_be_sliced(&self, ty: &Ty) -> bool {
        ty.iter()
            .any(|atom| matches!(atom, Atom::Ext(path, _) if self.pack.types.sliced.contains(path)))
    }

    /// The code shows that the index is the position of one element, and no range.
    pub(crate) fn is_position(&self, file: FileId, span: Span) -> bool {
        let ty = self.ty_of_expr(file, span);
        matches!(ty.as_slice(), [Atom::Ext(path, _)] if *path == self.pack.types.position)
    }

    /// A tuple of the types.
    pub(crate) fn tuple_of(&self, args: Vec<Ty>) -> Ty {
        match self.pack.types.tuples.first() {
            Some(tuple) => vec![Atom::Ext(tuple.clone(), args)],
            None => unknown(),
        }
    }

    /// The group of the table for a method of a type outside the project. None when the project
    /// adds a method of the name to the type: the code does not say which one a call takes.
    fn standard_of(&self, path: &str, name: &str) -> Option<&Standard> {
        let table = self.pack.types.standard.get(path)?;
        let added = [
            Wide::Outside(path.to_owned()),
            Wide::Outside(SLICE.to_owned()),
            Wide::Any,
            Wide::ByRef,
        ];
        let added = !name.is_empty() && added.iter().any(|w| self.wide_declares(w, name));
        (!added).then_some(table)
    }

    /// What the method `name` of the standard type of `object` gives.
    pub(crate) fn given_by_standard(&self, file: FileId, object: Span, name: &str) -> Option<Ty> {
        if !self
            .pack
            .types
            .standard
            .values()
            .any(|s| s.gives.contains_key(name))
        {
            return None;
        }
        let object = self.through_pointers(&self.ty_of_expr(file, object), name);
        let [atom @ Atom::Ext(path, args)] = object.as_slice() else {
            return None;
        };
        let form = self.standard_of(path, name)?.gives.get(name)?;
        Some(made(form, atom, args))
    }

    /// What a loop over a value of a type outside the project yields.
    pub(crate) fn standard_element(&self, atom: &Atom) -> Ty {
        let Atom::Ext(path, args) = atom else {
            return unknown_after(atom);
        };
        self.standard_of(path, "")
            .and_then(|s| s.element.as_ref())
            .map_or_else(unknown, |form| made(form, atom, args))
    }

    /// The type of a name that the code takes out of a value.
    pub(crate) fn pattern_ty(&self, file: FileId, pattern: &Pattern) -> Ty {
        let mut ty = match pattern.source {
            Source::Value(span) => self.ty_of_expr(file, span),
            Source::Type(span) => self.ty_of_annotation(file, span, None),
        };
        for step in &pattern.steps {
            ty = match *step {
                Step::Element => {
                    // A loop over a pointer to a collection is rare, and the language rejects
                    // most of them, so a pointer is passed through.
                    self.iter_elem(&self.through_pointers(&ty, ""))
                }
                Step::Tuple(index) => self.tuple_at(&ty, index),
                Step::Part { head, index } => self.part_ty(file, &ty, head, index),
                Step::Field { head, name } => self.field_ty(file, head, name),
                Step::Closure { member, index } => self.closure_ty(file, &ty, member, index),
            };
        }
        ty
    }

    /// The parameter `index` of a closure that the method at `member` of the object takes.
    fn closure_ty(&self, file: FileId, object: &Ty, member: Span, index: usize) -> Ty {
        let name = self.facts(file).name_at(member).unwrap_or_default();
        let object = self.through_pointers(object, name);
        let [atom] = object.as_slice() else {
            return unknown();
        };
        let Atom::Ext(path, args) = atom else {
            return unknown_after(atom);
        };
        self.standard_of(path, name)
            .and_then(|s| s.takes.get(name))
            .and_then(|forms| forms.get(index))
            .map_or_else(unknown, |form| made(form, atom, args))
    }

    /// The name of a pattern's head and what it resolves to.
    fn head_of(&self, file: FileId, head: Span) -> Option<(String, Outcome)> {
        let at = self.name_of_written(file, head);
        let facts = self.facts(file);
        let reference = facts.ref_at(at)?;
        let name = facts.name_at(at)?.to_owned();
        Some((name, self.resolve_reference_inner(file, reference).outcome))
    }

    /// The position of a tuple struct or a variant. Of a standard variant, the argument of the
    /// value that the table names.
    fn part_ty(&self, file: FileId, object: &Ty, head: Span, index: usize) -> Ty {
        let Some((name, outcome)) = self.head_of(file, head) else {
            return unknown();
        };
        match outcome {
            Outcome::Resolved(Target::Entity(entity)) => {
                let Some(id) = self.sole(&entity) else {
                    return unknown();
                };
                let part = self.def(id).written().and_then(|w| w.parts.get(index));
                part.map_or_else(unknown, |&part| self.outward_ty(id.file(), part, None))
            }
            // The type of the value says which variant the head can be.
            Outcome::Unresolved(Reason::NoBinding) | Outcome::Resolved(Target::Outside(_)) => {
                let object = self.through_pointers(object, "");
                let [Atom::Ext(path, args)] = object.as_slice() else {
                    return unknown();
                };
                let variants = self.pack.types.variants.get(path);
                variants
                    .and_then(|v| v.get(&name))
                    .filter(|_| index == 0)
                    .and_then(|&n| args.get(n))
                    .cloned()
                    .unwrap_or_else(unknown)
            }
            _ => unknown(),
        }
    }

    /// The field of the struct or the variant that the head names.
    fn field_ty(&self, file: FileId, head: Span, field: Span) -> Ty {
        let Some((_, Outcome::Resolved(Target::Entity(entity)))) = self.head_of(file, head) else {
            return unknown();
        };
        if self.sole(&entity).is_none() {
            return unknown();
        }
        // A shorthand field binds its own name, which is no reference: read the text.
        let name = self.file(file).slice(field);
        let found = self.parts_of_type(&entity, name, FIELDS, (file, field.start));
        match found.as_slice() {
            [one] => self.def_ty(*one),
            _ => unknown(),
        }
    }

    /// The one declaration of the entity, when no other build declares another one under its name.
    fn sole(&self, entity: &Entity) -> Option<crate::outcome::DefId> {
        match entity.sites() {
            [one] if !self.has_other_twin(*one) => Some(*one),
            _ => None,
        }
    }
}
