//! The order of the base classes of a class: the order in which a lookup visits them.
//!
//! The pack chooses the order. The C3 linearization puts a class before its bases and keeps the
//! order of each list of bases. When no such order exists, the pack chooses between no order and
//! the depth-first order. A base that the project does not declare is a class with no bases.

use std::rc::Rc;

use crate::facts::Expr;
use crate::inventory::FileId;
use crate::outcome::DefId;
use crate::resolver::{QueryKey, QueryValue, Resolver};
use crate::span::Span;
use crate::tables::{ClassOrder, Inconsistent};
use crate::typing::Atom;

/// A class in an order: a class of the project, or a base that the project does not declare.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Ancestor {
    Class(DefId),
    /// A base that the code names and the project does not declare, by the text of its name.
    Outside(String),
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
        let bases = self.bases_of(class)?;
        let mut lists: Vec<Vec<Ancestor>> = Vec::new();
        for base in &bases {
            lists.push(match base {
                Ancestor::Class(c) => self.class_order(*c)?.to_vec(),
                Ancestor::Outside(_) => vec![base.clone()],
            });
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

    fn depth_first(&self, class: DefId) -> Result<Rc<[Ancestor]>, Failure> {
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
        if let Ancestor::Class(class) = node {
            for base in self.bases_of(class)? {
                self.walk(base, out)?;
            }
        }
        Ok(())
    }

    /// The bases that the header of a class names, in order. A base that adds no members, such as
    /// `Generic[T]`, is out: a runtime can leave it out too, so it must not break the order.
    fn bases_of(&self, class: DefId) -> Result<Vec<Ancestor>, Failure> {
        if self.limit_hit() {
            return Err(Failure::TooDeep);
        }
        let file = class.file();
        let bases = self
            .def(class)
            .written()
            .map(|w| w.bases.clone())
            .unwrap_or_default();
        bases
            .into_iter()
            .map(|base| {
                let head = self.base_head(file, base);
                let ty = self.ty_of_expr(file, head);
                if self.limit_hit() || ty.contains(&Atom::TooDeep) {
                    return Err(Failure::TooDeep);
                }
                match ty.as_slice() {
                    [Atom::Class(c)] => Ok(Ancestor::Class(*c)),
                    _ => Ok(Ancestor::Outside(self.last_name(file, head))),
                }
            })
            .filter(|base| match base {
                Ok(Ancestor::Outside(text)) => !self.adds_no_members(text),
                _ => true,
            })
            .collect()
    }

    /// `Base[int]` names the class `Base`.
    fn base_head(&self, file: FileId, base: Span) -> Span {
        match self.facts(file).exprs.get(&base) {
            Some(Expr::Index { head, .. }) => *head,
            _ => base,
        }
    }
}
