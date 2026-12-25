//! A model of the name-resolution kernel on salsa 0.29.
//!
//! The language is a tiny Python-like one. Per-file facts are a pure function of the text.
//! Names, types, class orders and members call each other, with no depth argument anywhere.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub mod hand;

// ---------------------------------------------------------------- inputs and identities

#[salsa::input(debug)]
pub struct File {
    #[returns(ref)]
    pub path: String,
    #[returns(ref)]
    pub text: String,
}

/// The files of the project, in path order.
#[salsa::input(singleton)]
pub struct Project {
    #[returns(ref)]
    pub files: Vec<File>,
}

#[salsa::interned(debug)]
pub struct Name<'db> {
    #[returns(ref)]
    pub text: String,
}

/// A declaration: a file and a qualified name (`x`, or `A.m` for a member of a class).
#[salsa::interned(debug)]
pub struct Def<'db> {
    #[returns(copy)]
    pub file: File,
    #[returns(ref)]
    pub qual: String,
}

// ---------------------------------------------------------------- per-file facts

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Expr {
    Name(String),
    Call(Box<Expr>),
    Attr(Box<Expr>, String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DefFact {
    Class { bases: Vec<Expr> },
    /// `x = expr`
    Value(Expr),
    /// `x: expr = ...`, and a field `f: expr` of a class
    Annotated(Expr),
    Import { module: String, name: String },
    Method,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RefFact {
    pub expr: Expr,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Facts {
    /// By qualified name. The last binding of a name wins (the model has no flow).
    pub defs: BTreeMap<String, DefFact>,
    pub refs: Vec<RefFact>,
}

fn parse_expr(text: &str) -> Expr {
    let mut parts = text.trim().split('.');
    let one = |part: &str, base: Option<Expr>| {
        let (name, call) = match part.trim().strip_suffix("()") {
            Some(name) => (name, true),
            None => (part.trim(), false),
        };
        let expr = match base {
            None => Expr::Name(name.to_owned()),
            Some(base) => Expr::Attr(Box::new(base), name.to_owned()),
        };
        if call { Expr::Call(Box::new(expr)) } else { expr }
    };
    let mut expr = one(parts.next().expect("a name"), None);
    for part in parts {
        expr = one(part, Some(expr));
    }
    expr
}

/// One reference for the name and one for each attribute.
fn refs_of(expr: &Expr, out: &mut Vec<RefFact>) {
    match expr {
        Expr::Name(name) => out.push(RefFact { expr: expr.clone(), text: name.clone() }),
        Expr::Call(inner) => refs_of(inner, out),
        Expr::Attr(base, name) => {
            refs_of(base, out);
            out.push(RefFact { expr: expr.clone(), text: name.clone() });
        }
    }
}

pub fn parse(text: &str) -> Facts {
    let mut facts = Facts::default();
    let mut class: Option<String> = None;
    for line in text.lines() {
        let body = line.trim();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        let indented = line.starts_with(' ');
        if !indented {
            class = None;
        }
        let qual = |name: &str| match (&class, indented) {
            (Some(class), true) => format!("{class}.{name}"),
            _ => name.to_owned(),
        };
        if let Some(rest) = body.strip_prefix("class ") {
            let rest = rest.trim_end_matches(':').trim();
            let (name, bases) = match rest.split_once('(') {
                Some((name, bases)) => (name.trim(), bases.trim_end_matches(')')),
                None => (rest, ""),
            };
            let bases: Vec<Expr> =
                bases.split(',').filter(|b| !b.trim().is_empty()).map(parse_expr).collect();
            for base in &bases {
                refs_of(base, &mut facts.refs);
            }
            facts.defs.insert(name.to_owned(), DefFact::Class { bases });
            class = Some(name.to_owned());
        } else if let Some(rest) = body.strip_prefix("def ") {
            let name = rest.split('(').next().expect("a name").trim();
            facts.defs.insert(qual(name), DefFact::Method);
        } else if let Some(rest) = body.strip_prefix("from ") {
            let (module, name) = rest.split_once(" import ").expect("an import");
            let fact = DefFact::Import { module: module.trim().to_owned(), name: name.trim().to_owned() };
            facts.defs.insert(name.trim().to_owned(), fact);
        } else if let Some((name, rest)) = body.split_once(':') {
            let annotation = parse_expr(rest.split('=').next().expect("an annotation"));
            refs_of(&annotation, &mut facts.refs);
            facts.defs.insert(qual(name.trim()), DefFact::Annotated(annotation));
        } else if let Some((name, value)) = body.split_once('=') {
            let value = parse_expr(value);
            refs_of(&value, &mut facts.refs);
            facts.defs.insert(qual(name.trim()), DefFact::Value(value));
        } else {
            refs_of(&parse_expr(body), &mut facts.refs);
        }
    }
    facts
}

// ---------------------------------------------------------------- answers

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum Reason {
    NotFound,
    NoModule,
    NoMember,
    /// The bases of a class have no consistent order.
    NoOrder,
    NotAClass,
    NotCallable,
    /// The declaration takes part in a cycle of declarations.
    Cyclic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum Ty<'db> {
    Instance(Def<'db>),
    Class(Def<'db>),
    Function(Def<'db>),
    Unknown(Reason),
}

pub type Found<'db> = Result<Def<'db>, Reason>;

// ---------------------------------------------------------------- queries

#[salsa::tracked(returns(ref))]
pub fn facts(db: &dyn salsa::Database, file: File) -> Facts {
    parse(file.text(db))
}

/// One declaration of a file. It stands between the whole facts of the file and the queries on
/// the declaration, so an edit elsewhere in the file ends here.
#[salsa::tracked(returns(ref))]
pub fn def_fact<'db>(db: &'db dyn salsa::Database, def: Def<'db>) -> Option<DefFact> {
    facts(db, def.file(db)).defs.get(def.qual(db)).cloned()
}

#[salsa::tracked(returns(ref))]
pub fn ref_fact(db: &dyn salsa::Database, file: File, index: u32) -> Option<RefFact> {
    facts(db, file).refs.get(index as usize).cloned()
}

#[salsa::tracked(returns(copy))]
pub fn module<'db>(db: &'db dyn salsa::Database, name: Name<'db>) -> Option<File> {
    let want = format!("{}.py", name.text(db));
    Project::get(db).files(db).iter().copied().find(|file| *file.path(db) == want)
}

fn cyclic_found<'db>(_db: &'db dyn salsa::Database, _id: salsa::Id, _file: File, _name: Name<'db>) -> Found<'db> {
    Err(Reason::Cyclic)
}

/// A name at the top level of a file, through imports.
#[salsa::tracked(returns(copy), cycle_result = cyclic_found)]
pub fn resolve_name<'db>(db: &'db dyn salsa::Database, file: File, name: Name<'db>) -> Found<'db> {
    let def = Def::new(db, file, name.text(db).clone());
    match def_fact(db, def) {
        None => Err(Reason::NotFound),
        Some(DefFact::Import { module: from, name: imported }) => {
            let from = module(db, Name::new(db, from.clone())).ok_or(Reason::NoModule)?;
            resolve_name(db, from, Name::new(db, imported.clone()))
        }
        Some(_) => Ok(def),
    }
}

fn cyclic_ty<'db>(_db: &'db dyn salsa::Database, _id: salsa::Id, _def: Def<'db>) -> Ty<'db> {
    Ty::Unknown(Reason::Cyclic)
}

#[cfg(feature = "fixpoint")]
fn initial_ty<'db>(_db: &'db dyn salsa::Database, _id: salsa::Id, _last: Option<&Ty<'db>>, _def: Def<'db>) -> Ty<'db> {
    Ty::Unknown(Reason::Cyclic)
}

/// The type of a declaration.
#[cfg_attr(not(feature = "fixpoint"), salsa::tracked(returns(copy), cycle_result = cyclic_ty))]
#[cfg_attr(feature = "fixpoint", salsa::tracked(returns(copy), cycle_initial = initial_ty))]
pub fn def_ty<'db>(db: &'db dyn salsa::Database, def: Def<'db>) -> Ty<'db> {
    let file = def.file(db);
    match def_fact(db, def) {
        None => Ty::Unknown(Reason::NotFound),
        Some(DefFact::Class { .. }) => Ty::Class(def),
        Some(DefFact::Method) => Ty::Function(def),
        Some(DefFact::Value(value)) => expr_ty(db, file, value),
        Some(DefFact::Annotated(annotation)) => match expr_ty(db, file, annotation) {
            Ty::Class(class) => Ty::Instance(class),
            Ty::Unknown(reason) => Ty::Unknown(reason),
            _ => Ty::Unknown(Reason::NotAClass),
        },
        Some(DefFact::Import { .. }) => unreachable!("a name never resolves to an import"),
    }
}

pub fn expr_ty<'db>(db: &'db dyn salsa::Database, file: File, expr: &Expr) -> Ty<'db> {
    match expr {
        Expr::Call(callee) => match expr_ty(db, file, callee) {
            Ty::Class(class) => Ty::Instance(class),
            Ty::Unknown(reason) => Ty::Unknown(reason),
            _ => Ty::Unknown(Reason::NotCallable),
        },
        _ => match expr_target(db, file, expr) {
            Ok(def) => def_ty(db, def),
            Err(reason) => Ty::Unknown(reason),
        },
    }
}

/// The declaration that an expression names.
pub fn expr_target<'db>(db: &'db dyn salsa::Database, file: File, expr: &Expr) -> Found<'db> {
    match expr {
        Expr::Name(name) => resolve_name(db, file, Name::new(db, name.clone())),
        Expr::Attr(receiver, name) => match expr_ty(db, file, receiver) {
            Ty::Instance(class) | Ty::Class(class) => member(db, class, Name::new(db, name.clone())),
            Ty::Function(_) => Err(Reason::NoMember),
            Ty::Unknown(reason) => Err(reason),
        },
        Expr::Call(_) => Err(Reason::NotFound),
    }
}

type Order<'db> = Result<Vec<Def<'db>>, Reason>;

fn cyclic_order<'db>(_db: &'db dyn salsa::Database, _id: salsa::Id, _class: Def<'db>) -> Order<'db> {
    Err(Reason::Cyclic)
}

#[cfg(feature = "fixpoint")]
fn initial_order<'db>(_db: &'db dyn salsa::Database, _id: salsa::Id, _last: Option<&Order<'db>>, _class: Def<'db>) -> Order<'db> {
    Err(Reason::Cyclic)
}

/// The C3 order of a class: the class, then its ancestors.
#[cfg_attr(not(feature = "fixpoint"), salsa::tracked(returns(ref), cycle_result = cyclic_order))]
#[cfg_attr(feature = "fixpoint", salsa::tracked(returns(ref), cycle_initial = initial_order))]
pub fn class_order<'db>(db: &'db dyn salsa::Database, class: Def<'db>) -> Order<'db> {
    let Some(DefFact::Class { bases }) = def_fact(db, class) else {
        return Err(Reason::NotAClass);
    };
    let mut rows: Vec<Vec<Def<'db>>> = Vec::new();
    let mut direct = Vec::new();
    for base in bases {
        match expr_ty(db, class.file(db), base) {
            Ty::Class(base) => {
                rows.push(class_order(db, base).clone()?);
                direct.push(base);
            }
            Ty::Unknown(reason) => return Err(reason),
            _ => return Err(Reason::NotAClass),
        }
    }
    rows.push(direct);
    let mut order = vec![class];
    loop {
        rows.retain(|row| !row.is_empty());
        if rows.is_empty() {
            return Ok(order);
        }
        let head = rows
            .iter()
            .map(|row| row[0])
            .find(|head| !rows.iter().any(|row| row[1..].contains(head)))
            .ok_or(Reason::NoOrder)?;
        order.push(head);
        for row in &mut rows {
            if row[0] == head {
                row.remove(0);
            }
        }
    }
}

fn cyclic_member<'db>(_db: &'db dyn salsa::Database, _id: salsa::Id, _class: Def<'db>, _name: Name<'db>) -> Found<'db> {
    Err(Reason::Cyclic)
}

/// A member of a class, through its order. It can be the place where a cycle closes (a base
/// that is written as a member of an instance of the class), so it declares the cyclic answer.
#[cfg_attr(not(feature = "member_panics"), salsa::tracked(returns(copy), cycle_result = cyclic_member))]
#[cfg_attr(feature = "member_panics", salsa::tracked(returns(copy)))]
pub fn member<'db>(db: &'db dyn salsa::Database, class: Def<'db>, name: Name<'db>) -> Found<'db> {
    let order = class_order(db, class).as_ref().map_err(|reason| *reason)?;
    for ancestor in order {
        let qual = format!("{}.{}", ancestor.qual(db), name.text(db));
        let def = Def::new(db, ancestor.file(db), qual);
        if def_fact(db, def).is_some() {
            return Ok(def);
        }
    }
    Err(Reason::NoMember)
}

/// The one outcome of a reference.
#[salsa::tracked(returns(copy))]
pub fn reference<'db>(db: &'db dyn salsa::Database, file: File, index: u32) -> Found<'db> {
    match ref_fact(db, file, index) {
        Some(fact) => expr_target(db, file, &fact.expr),
        None => Err(Reason::NotFound),
    }
}

// ---------------------------------------------------------------- the database

/// The names of the queries that ran, in order.
pub type Log = Arc<Mutex<Vec<String>>>;

#[salsa::db]
#[derive(Clone)]
pub struct Db {
    storage: salsa::Storage<Self>,
    pub log: Log,
}

#[salsa::db]
impl salsa::Database for Db {}

impl Default for Db {
    fn default() -> Self {
        let log = Log::default();
        let events = Arc::clone(&log);
        let storage = salsa::Storage::new(Some(Box::new(move |event: salsa::Event| {
            let text = match event.kind {
                salsa::EventKind::WillExecute { database_key } => format!("run {database_key:?}"),
                salsa::EventKind::DidValidateMemoizedValue { database_key } => format!("ok {database_key:?}"),
                salsa::EventKind::WillIterateCycle { database_key, .. } => format!("iterate {database_key:?}"),
                _ => return,
            };
            events.lock().expect("the log").push(text);
        })));
        Db { storage, log }
    }
}

impl Db {
    pub fn with_files(files: &[(&str, &str)]) -> Db {
        let db = Db::default();
        let mut all: Vec<File> =
            files.iter().map(|(path, text)| File::new(&db, (*path).to_owned(), (*text).to_owned())).collect();
        all.sort_by(|a, b| a.path(&db).cmp(b.path(&db)));
        Project::new(&db, all);
        db
    }

    pub fn file(&self, path: &str) -> File {
        *Project::get(self).files(self).iter().find(|file| file.path(self) == path).expect("the file")
    }

    /// (kind, query name) counts since the last call.
    pub fn take_counts(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for line in std::mem::take(&mut *self.log.lock().expect("the log")) {
            let key = line.split('(').next().expect("a name").to_owned();
            *counts.entry(key).or_insert(0) += 1;
        }
        counts
    }
}

/// Every reference of the project as (path, index, text), in path order then source order.
pub fn all_refs(db: &Db) -> Vec<(File, u32, String, String)> {
    let mut out = Vec::new();
    for file in Project::get(db).files(db) {
        for (index, fact) in facts(db, *file).refs.iter().enumerate() {
            out.push((*file, index as u32, file.path(db).clone(), fact.text.clone()));
        }
    }
    out
}

pub fn show<'db>(db: &'db dyn salsa::Database, found: Found<'db>) -> String {
    match found {
        Ok(def) => format!("resolved {}:{}", def.file(db).path(db), def.qual(db)),
        Err(reason) => format!("unresolved {reason:?}"),
    }
}
