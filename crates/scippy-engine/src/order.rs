//! The order of the base classes of a class: the order in which a lookup visits them.
//!
//! The pack chooses the order. The C3 linearization puts a class before its bases and keeps the
//! order of each list of bases. When no such order exists, the pack chooses between no order and
//! the depth-first order. A base that the project does not declare is a class with no bases.

use std::rc::Rc;

use scippy_model::DeclKind;

use crate::facts::Expr;
use crate::inventory::FileId;
use crate::outcome::{DefId, Outcome, Target};
use crate::resolver::{QueryKey, QueryValue, Resolver};
use crate::span::Span;
use crate::tables::{ClassOrder, Inconsistent};
use crate::typing::Atom;

/// A class in an order: a class of the project, or a base that the project does not declare.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Ancestor {
    Class(DefId),
    /// One of these classes, such as a class that two branches declare. Only a class with one base
    /// has one, as the last in its order.
    Choice(Vec<DefId>),
    /// A base that the code names and the project does not declare, by the text of its name.
    Outside(String),
}

impl Ancestor {
    /// The classes of the project that it can be.
    pub(crate) fn classes(&self) -> &[DefId] {
        match self {
            Self::Class(class) => std::slice::from_ref(class),
            Self::Choice(all) => all,
            Self::Outside(_) => &[],
        }
    }
}

/// Why a class has no order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The bases have a cycle or no consistent order.
    NoOrder,
    /// The hierarchy is deeper than the engine follows.
    TooDeep,
}

impl Resolver<'_> {
    /// The head of the class names bases, and they have a cycle or no consistent order. It is a
    /// question of its own, with a fresh budget.
    pub fn has_no_order(&self, class: DefId) -> bool {
        self.begin_reference();
        self.def(class)
            .written()
            .is_some_and(|w| !w.bases.is_empty())
            && matches!(self.class_order(class), Err(Failure::NoOrder))
    }

    /// The order of `class`: the class first, then its bases.
    pub fn class_order(&self, class: DefId) -> Result<Rc<[Ancestor]>, Failure> {
        if self.limit_hit() {
            return Err(Failure::TooDeep);
        }
        let value = self.queries.get(QueryKey::Order(class), self);
        match value {
            _ if self.limit_hit() => Err(Failure::TooDeep),
            QueryValue::Order(result) => result,
            QueryValue::Outcome(_) | QueryValue::Type(_) => Err(Failure::NoOrder),
        }
    }

    pub(crate) fn compute_order(&self, class: DefId) -> Result<Rc<[Ancestor]>, Failure> {
        match self.pack.types.class_order {
            ClassOrder::DepthFirst => self.depth_first(class),
            ClassOrder::Breadth => Ok(self.levels(class)?.concat().into()),
            ClassOrder::Linear(on_inconsistent) => match self.merge(class) {
                Err(Failure::NoOrder) if on_inconsistent == Inconsistent::DepthFirst => {
                    self.depth_first(class)
                }
                result => result,
            },
        }
    }

    /// The C3 merge of the orders of the bases and the list of the bases.
    fn merge(&self, class: DefId) -> Result<Rc<[Ancestor]>, Failure> {
        let mut bases = self.bases_of(class)?;
        let mut lists: Vec<Vec<Ancestor>> = Vec::new();
        for base in &bases {
            lists.push(match base {
                Ancestor::Class(c) => self.class_order(*c)?.to_vec(),
                Ancestor::Choice(_) | Ancestor::Outside(_) => vec![base.clone()],
            });
        }
        // Beside other bases, each class of a choice gives an order of its own. The engine follows
        // none of them.
        if bases.len() > 1 {
            for ancestor in lists.iter_mut().flatten().chain(&mut bases) {
                if let Ancestor::Choice(all) = ancestor {
                    *ancestor = Ancestor::Outside(self.def(all[0]).name.clone());
                }
            }
        }
        lists.push(bases);
        let mut out = vec![Ancestor::Class(class)];
        loop {
            lists.retain(|l| !l.is_empty());
            if lists.is_empty() {
                return Ok(out.into());
            }
            let head = lists
                .iter()
                .map(|l| &l[0])
                .find(|h| lists.iter().all(|l| !l[1..].contains(h)))
                .ok_or(Failure::NoOrder)?
                .clone();
            for list in &mut lists {
                if list[0] == head {
                    list.remove(0);
                }
            }
            out.push(head);
        }
    }

    /// The class, then its bases, then theirs: each at the smallest depth that reaches it. In a
    /// level the classes of the project come before the bases outside it.
    pub(crate) fn levels(&self, class: DefId) -> Result<Vec<Vec<Ancestor>>, Failure> {
        let mut seen = vec![Ancestor::Class(class)];
        let mut levels = vec![seen.clone()];
        loop {
            if self.limit_hit() {
                return Err(Failure::TooDeep);
            }
            let mut next = Vec::new();
            for ancestor in levels.iter().next_back().into_iter().flatten() {
                for class in ancestor.classes() {
                    for base in self.bases_of(*class)? {
                        if !seen.contains(&base) {
                            seen.push(base.clone());
                            next.push(base);
                        }
                    }
                }
            }
            if next.is_empty() {
                return Ok(levels);
            }
            next.sort_by_key(|a| matches!(a, Ancestor::Outside(_)));
            levels.push(next);
        }
    }

    pub(crate) fn depth_first(&self, class: DefId) -> Result<Rc<[Ancestor]>, Failure> {
        let mut out = Vec::new();
        self.walk(Ancestor::Class(class), &mut out)?;
        Ok(out.into())
    }

    fn walk(&self, node: Ancestor, out: &mut Vec<Ancestor>) -> Result<(), Failure> {
        if self.limit_hit() {
            return Err(Failure::TooDeep);
        }
        if out.contains(&node) {
            return Ok(());
        }
        out.push(node.clone());
        match node {
            Ancestor::Class(class) => {
                for base in self.bases_of(class)? {
                    self.walk(base, out)?;
                }
            }
            Ancestor::Choice(all) => {
                for class in all {
                    self.walk(Ancestor::Class(class), out)?;
                }
            }
            Ancestor::Outside(_) => {}
        }
        Ok(())
    }

    /// The classes whose members are those of the class itself: the class, the classes that it is
    /// written as, such as `U` in `type T U`, and the bases that merge into one of these. A class
    /// has what their bodies declare, but not what is declared outside the bodies of the others.
    /// The names are of the types outside the project among them that can add members.
    pub(crate) fn merged_classes(&self, class: DefId) -> (Vec<DefId>, Vec<String>) {
        let mut classes = vec![class];
        let mut outside = Vec::new();
        let mut next = 0;
        while let Some(&class) = classes.get(next) {
            next += 1;
            let mut found = Vec::new();
            for atom in self.written_as(class).into_iter().flatten() {
                match atom {
                    Atom::Inst(c, _) => found.push(Ancestor::Class(c)),
                    Atom::Ext(name, _) => found.push(Ancestor::Outside(name)),
                    Atom::Builtin(name, _) if self.pack.types.base_members.contains_key(&name) => {
                        found.push(Ancestor::Outside(name));
                    }
                    _ => {}
                }
            }
            if let Some(written) = self.def(class).written().filter(|w| w.merged_bases) {
                let bases = written.bases.iter();
                found.extend(bases.filter_map(|b| self.base_at(class, *b).ok().flatten()));
            }
            for ancestor in found {
                if let Ancestor::Outside(name) = ancestor {
                    outside.push(name);
                } else {
                    for &c in ancestor.classes() {
                        if !classes.contains(&c) {
                            classes.push(c);
                        }
                    }
                }
            }
        }
        (classes, outside)
    }

    /// The bases that the header of a class names, in order, with those of the classes whose
    /// members it has as its own. A base that adds no members, such as `Generic[T]`, is out: its
    /// place never matters.
    pub(crate) fn bases_of(&self, class: DefId) -> Result<Vec<Ancestor>, Failure> {
        if self.limit_hit() {
            return Err(Failure::TooDeep);
        }
        let mut out: Vec<Ancestor> = Vec::new();
        for one in self.merged_classes(class).0 {
            let written = self.def(one).written().filter(|w| !w.merged_bases);
            for base in written.map(|w| w.bases.clone()).unwrap_or_default() {
                if let Some(found) = self.base_at(one, base)?
                    && !out.contains(&found)
                {
                    out.push(found);
                }
            }
        }
        Ok(out)
    }

    /// What the base at `base` in the head of `class` names, or nothing when it adds no members.
    fn base_at(&self, class: DefId, base: Span) -> Result<Option<Ancestor>, Failure> {
        let file = class.file();
        let head = self.base_head(file, base);
        if let Some(unnamed) = self.written_class(file, head) {
            return Ok(Some(Ancestor::Class(unnamed)));
        }
        let ty = self.ty_of_expr(file, head);
        if self.limit_hit() || ty.contains(&Atom::TooDeep) {
            return Err(Failure::TooDeep);
        }
        // An alias names its class as an instance of it.
        let instance = |atom: &Atom| matches!(atom, Atom::Inst(..));
        let alias = ty.iter().any(instance) && self.names_alias(file, head);
        let classes: Option<Vec<DefId>> = ty
            .iter()
            .map(|atom| match atom {
                Atom::Class(c) => Some(*c),
                Atom::Inst(c, _) if alias => Some(*c),
                _ => None,
            })
            .collect();
        let found = match classes.unwrap_or_default().as_slice() {
            [] => {
                let name = self.last_name(file, head);
                if self.adds_no_members(&name) {
                    return Ok(None);
                }
                Ancestor::Outside(name)
            }
            [one] => Ancestor::Class(*one),
            several => self.choice(class, several),
        };
        Ok(Some(found))
    }

    /// The name at `span` stands for a type alias.
    fn names_alias(&self, file: FileId, span: Span) -> bool {
        let facts = self.facts(file);
        let reference = facts
            .index
            .qualified
            .get(&span)
            .copied()
            .or_else(|| facts.ref_at(span));
        let Some(reference) = reference else {
            return false;
        };
        let Outcome::Resolved(Target::Entity(entity)) =
            self.resolve_reference_inner(file, reference).outcome
        else {
            return false;
        };
        let alias = |id: &DefId| self.def(*id).kind() == Some(DeclKind::TypeAlias);
        entity.sites().iter().all(alias)
    }

    /// The base that can be each of several classes. The header runs before the declarations
    /// that follow it in its scope, so those are none of them.
    fn choice(&self, class: DefId, several: &[DefId]) -> Ancestor {
        let own = self.def(class);
        let before = |c: &&DefId| {
            let def = self.def(**c);
            c.file() != class.file()
                || def.scope != own.scope
                || def.name_span.start < own.name_span.start
        };
        match several.iter().filter(before).copied().collect::<Vec<_>>() {
            one if one.len() == 1 => Ancestor::Class(one[0]),
            none if none.is_empty() => Ancestor::Choice(several.to_vec()),
            all => Ancestor::Choice(all),
        }
    }

    /// The class and every class of the project that it derives from, by each way that a choice
    /// leaves open.
    pub(crate) fn lineage(&self, class: DefId) -> Result<Vec<DefId>, Failure> {
        let mut out = Vec::new();
        let mut todo = vec![class];
        while let Some(next) = todo.pop() {
            if out.contains(&next) {
                continue;
            }
            for ancestor in self.class_order(next)?.iter() {
                match ancestor {
                    Ancestor::Class(c) if !out.contains(c) => out.push(*c),
                    Ancestor::Choice(all) => todo.extend(all),
                    Ancestor::Class(_) | Ancestor::Outside(_) => {}
                }
            }
        }
        Ok(out)
    }

    /// `Base[int]` names the class `Base`.
    fn base_head(&self, file: FileId, base: Span) -> Span {
        match self.facts(file).exprs.get(&base) {
            Some(Expr::Index { head, .. }) => *head,
            _ => base,
        }
    }
}
