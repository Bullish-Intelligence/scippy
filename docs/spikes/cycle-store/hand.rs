//! The same kernel with no framework: one store that finds cycles on the way.
//!
//! The store is the whole "engine". A key that is asked for while its own search is open closes
//! a cycle. Every key on the stack from that key up is a member of the cycle, and each member
//! gets its declared cyclic answer. Every stored answer is final, so the answers do not depend
//! on the order of the questions. There is no depth argument.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use crate::{DefFact, Expr, Facts, Reason, parse};

// ---------------------------------------------------------------- the store (the engine)

struct Frame {
    /// The lowest place on the stack that a search from this frame found open.
    low: usize,
}

pub struct Store<K, V> {
    done: RefCell<HashMap<K, V>>,
    open: RefCell<HashMap<K, usize>>,
    stack: RefCell<Vec<Frame>>,
    pub computed: RefCell<usize>,
}

impl<K: Clone + Eq + Hash, V: Clone> Store<K, V> {
    pub fn new() -> Self {
        Store { done: RefCell::default(), open: RefCell::default(), stack: RefCell::default(), computed: RefCell::new(0) }
    }

    /// The answer for `key`: `compute()`, or `cyclic` for a key that is on a cycle.
    pub fn get(&self, key: K, cyclic: V, compute: impl FnOnce() -> V) -> V {
        if let Some(value) = self.done.borrow().get(&key) {
            return value.clone();
        }
        if let Some(&at) = self.open.borrow().get(&key) {
            let mut stack = self.stack.borrow_mut();
            let top = stack.last_mut().expect("an open key has a frame");
            top.low = top.low.min(at);
            return cyclic;
        }
        let me = self.stack.borrow().len();
        self.stack.borrow_mut().push(Frame { low: usize::MAX });
        self.open.borrow_mut().insert(key.clone(), me);
        *self.computed.borrow_mut() += 1;
        let computed = compute();
        let frame = self.stack.borrow_mut().pop().expect("the frame");
        self.open.borrow_mut().remove(&key);
        // `low <= me`: a search below this key came back to it (`==`), or to a key under it (`<`).
        let on_cycle = frame.low <= me;
        if frame.low < me {
            let mut stack = self.stack.borrow_mut();
            let parent = stack.last_mut().expect("a key under this one is open");
            parent.low = parent.low.min(frame.low);
        }
        let value = if on_cycle { cyclic } else { computed };
        self.done.borrow_mut().insert(key, value.clone());
        value
    }
}

// ---------------------------------------------------------------- the kernel on the store

/// A declaration: a file and a qualified name.
pub type Def = (usize, Rc<str>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    Instance(Def),
    Class(Def),
    Function(Def),
    Unknown(Reason),
}

pub type Found = Result<Def, Reason>;
type Order = Result<Rc<[Def]>, Reason>;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Name(usize, Rc<str>),
    Ty(Def),
    Order(Def),
    Member(Def, Rc<str>),
}

#[derive(Clone)]
enum Value {
    Found(Found),
    Ty(Ty),
    Order(Order),
}

pub struct Hand {
    paths: Vec<String>,
    files: Vec<Facts>,
    store: Store<Key, Value>,
}

impl Hand {
    pub fn new(files: &[(&str, &str)]) -> Hand {
        let mut sorted: Vec<&(&str, &str)> = files.iter().collect();
        sorted.sort();
        Hand {
            paths: sorted.iter().map(|(path, _)| (*path).to_owned()).collect(),
            files: sorted.iter().map(|(_, text)| parse(text)).collect(),
            store: Store::new(),
        }
    }

    pub fn computed(&self) -> usize {
        *self.store.computed.borrow()
    }

    /// Every reference as (file, index, path, text).
    pub fn all_refs(&self) -> Vec<(usize, usize, String, String)> {
        let mut out = Vec::new();
        for (file, facts) in self.files.iter().enumerate() {
            for (index, fact) in facts.refs.iter().enumerate() {
                out.push((file, index, self.paths[file].clone(), fact.text.clone()));
            }
        }
        out
    }

    fn fact(&self, def: &Def) -> Option<&DefFact> {
        self.files[def.0].defs.get(&*def.1)
    }

    fn resolve_name(&self, file: usize, name: &str) -> Found {
        let key = Key::Name(file, name.into());
        let value = self.store.get(key, Value::Found(Err(Reason::Cyclic)), || {
            let def: Def = (file, name.into());
            Value::Found(match self.fact(&def) {
                None => Err(Reason::NotFound),
                Some(DefFact::Import { module, name }) => {
                    match self.paths.iter().position(|path| *path == format!("{module}.py")) {
                        Some(from) => self.resolve_name(from, name),
                        None => Err(Reason::NoModule),
                    }
                }
                Some(_) => Ok(def),
            })
        });
        let Value::Found(found) = value else { unreachable!() };
        found
    }

    fn def_ty(&self, def: &Def) -> Ty {
        let value = self.store.get(Key::Ty(def.clone()), Value::Ty(Ty::Unknown(Reason::Cyclic)), || {
            Value::Ty(match self.fact(def) {
                None => Ty::Unknown(Reason::NotFound),
                Some(DefFact::Class { .. }) => Ty::Class(def.clone()),
                Some(DefFact::Method) => Ty::Function(def.clone()),
                Some(DefFact::Value(value)) => self.expr_ty(def.0, value),
                Some(DefFact::Annotated(annotation)) => match self.expr_ty(def.0, annotation) {
                    Ty::Class(class) => Ty::Instance(class),
                    Ty::Unknown(reason) => Ty::Unknown(reason),
                    _ => Ty::Unknown(Reason::NotAClass),
                },
                Some(DefFact::Import { .. }) => unreachable!("a name never resolves to an import"),
            })
        });
        let Value::Ty(ty) = value else { unreachable!() };
        ty
    }

    fn expr_ty(&self, file: usize, expr: &Expr) -> Ty {
        match expr {
            Expr::Call(callee) => match self.expr_ty(file, callee) {
                Ty::Class(class) => Ty::Instance(class),
                Ty::Unknown(reason) => Ty::Unknown(reason),
                _ => Ty::Unknown(Reason::NotCallable),
            },
            _ => match self.expr_target(file, expr) {
                Ok(def) => self.def_ty(&def),
                Err(reason) => Ty::Unknown(reason),
            },
        }
    }

    fn expr_target(&self, file: usize, expr: &Expr) -> Found {
        match expr {
            Expr::Name(name) => self.resolve_name(file, name),
            Expr::Attr(receiver, name) => match self.expr_ty(file, receiver) {
                Ty::Instance(class) | Ty::Class(class) => self.member(&class, name),
                Ty::Function(_) => Err(Reason::NoMember),
                Ty::Unknown(reason) => Err(reason),
            },
            Expr::Call(_) => Err(Reason::NotFound),
        }
    }

    fn class_order(&self, class: &Def) -> Order {
        let value = self.store.get(Key::Order(class.clone()), Value::Order(Err(Reason::Cyclic)), || {
            Value::Order(self.compute_order(class))
        });
        let Value::Order(order) = value else { unreachable!() };
        order
    }

    fn compute_order(&self, class: &Def) -> Order {
        let Some(DefFact::Class { bases }) = self.fact(class) else {
            return Err(Reason::NotAClass);
        };
        let mut rows: Vec<Vec<Def>> = Vec::new();
        let mut direct = Vec::new();
        for base in bases {
            match self.expr_ty(class.0, base) {
                Ty::Class(base) => {
                    rows.push(self.class_order(&base)?.to_vec());
                    direct.push(base);
                }
                Ty::Unknown(reason) => return Err(reason),
                _ => return Err(Reason::NotAClass),
            }
        }
        rows.push(direct);
        let mut order = vec![class.clone()];
        loop {
            rows.retain(|row| !row.is_empty());
            if rows.is_empty() {
                return Ok(order.into());
            }
            let head = rows
                .iter()
                .map(|row| row[0].clone())
                .find(|head| !rows.iter().any(|row| row[1..].contains(head)))
                .ok_or(Reason::NoOrder)?;
            for row in &mut rows {
                if row[0] == head {
                    row.remove(0);
                }
            }
            order.push(head);
        }
    }

    fn member(&self, class: &Def, name: &str) -> Found {
        let key = Key::Member(class.clone(), name.into());
        let value = self.store.get(key, Value::Found(Err(Reason::Cyclic)), || {
            Value::Found((|| {
                for ancestor in self.class_order(class)?.iter() {
                    let def: Def = (ancestor.0, format!("{}.{name}", ancestor.1).into());
                    if self.fact(&def).is_some() {
                        return Ok(def);
                    }
                }
                Err(Reason::NoMember)
            })())
        });
        let Value::Found(found) = value else { unreachable!() };
        found
    }

    /// The one outcome of a reference, in the same words as the salsa kernel.
    pub fn reference(&self, file: usize, index: usize) -> String {
        match self.expr_target(file, &self.files[file].refs[index].expr) {
            Ok(def) => format!("resolved {}:{}", self.paths[def.0], def.1),
            Err(reason) => format!("unresolved {reason:?}"),
        }
    }
}
