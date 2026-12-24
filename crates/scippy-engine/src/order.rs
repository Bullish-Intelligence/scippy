//! The order of the base classes of a class: the order in which a lookup visits them.
//!
//! The pack chooses the order. The C3 linearization puts a class before its bases and keeps the
//! order of each list of bases. When no such order exists, the pack chooses between no order and
//! the depth-first order. A base that the project does not declare is a class with no bases.

use std::rc::Rc;

use crate::facts::Expr;
use crate::inventory::FileId;
use crate::outcome::DefId;
use crate::resolver::Resolver;
use crate::span::Span;
use crate::tables::{ClassOrder, Inconsistent};
use crate::typing::Atom;

/// How deep the search climbs through base classes.
pub(crate) const MAX_BASE_DEPTH: u32 = 32;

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

/// The stored order of one class.
#[derive(Clone)]
pub(crate) enum Linear {
    /// The order of the class is in progress. A second visit is a cycle.
    InProgress,
    Done(Rc<[Ancestor]>),
    Failed(Failure),
}

impl Resolver<'_> {
    /// The order of `class`: the class first, then its bases.
    pub fn class_order(&self, class: DefId, depth: u32) -> Result<Rc<[Ancestor]>, Failure> {
        if depth > MAX_BASE_DEPTH {
            return Err(Failure::TooDeep);
        }
        match self.orders.borrow().get(&class) {
            Some(Linear::Done(order)) => return Ok(Rc::clone(order)),
            Some(Linear::InProgress) => return Err(Failure::NoOrder),
            Some(Linear::Failed(failure)) => return Err(*failure),
            None => {}
        }
        self.orders.borrow_mut().insert(class, Linear::InProgress);
        let result = self.compute_order(class, depth);
        let stored = match &result {
            Ok(order) => Linear::Done(Rc::clone(order)),
            Err(failure) => Linear::Failed(*failure),
        };
        self.orders.borrow_mut().insert(class, stored);
        result
    }

    fn compute_order(&self, class: DefId, depth: u32) -> Result<Rc<[Ancestor]>, Failure> {
        match self.pack.types.class_order {
            ClassOrder::DepthFirst => self.depth_first(class, depth),
            ClassOrder::Linear(on_inconsistent) => match self.merge(class, depth) {
                Err(Failure::NoOrder) if on_inconsistent == Inconsistent::DepthFirst => {
                    self.depth_first(class, depth)
                }
                result => result,
            },
        }
    }

    /// The C3 merge of the orders of the bases and the list of the bases.
    fn merge(&self, class: DefId, depth: u32) -> Result<Rc<[Ancestor]>, Failure> {
        let bases = self.bases_of(class, depth)?;
        let mut lists: Vec<Vec<Ancestor>> = Vec::new();
        for base in &bases {
            lists.push(match base {
                Ancestor::Class(c) => self.class_order(*c, depth + 1)?.to_vec(),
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

    fn depth_first(&self, class: DefId, depth: u32) -> Result<Rc<[Ancestor]>, Failure> {
        let mut out = Vec::new();
        self.walk(Ancestor::Class(class), depth, &mut out)?;
        Ok(out.into())
    }

    fn walk(&self, node: Ancestor, depth: u32, out: &mut Vec<Ancestor>) -> Result<(), Failure> {
        if depth > MAX_BASE_DEPTH {
            return Err(Failure::TooDeep);
        }
        if out.contains(&node) {
            return Ok(());
        }
        out.push(node.clone());
        if let Ancestor::Class(class) = node {
            for base in self.bases_of(class, depth)? {
                self.walk(base, depth + 1, out)?;
            }
        }
        Ok(())
    }

    /// The bases that the header of a class names, in order.
    fn bases_of(&self, class: DefId, depth: u32) -> Result<Vec<Ancestor>, Failure> {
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
                match self.ty_of_expr(file, head, depth + 1).as_slice() {
                    [Atom::Class(c)] => Ok(Ancestor::Class(*c)),
                    [Atom::TooDeep] => Err(Failure::TooDeep),
                    _ => Ok(Ancestor::Outside(self.text(file, head).to_owned())),
                }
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
