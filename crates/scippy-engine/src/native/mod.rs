//! Native modules: what the code of one language gives to another one as a module.
//!
//! A pack says this in a query and in its `[exports]` table. A manifest names the module that a
//! build makes. The [`walk`] reads which names the module holds, with the outcomes that the link
//! of the pack already has: it parses nothing again and resolves nothing of its own.
//!
//! What the walk gives has no language: modules, classes, functions, values, and the declaration
//! that each one stands for. [`crate::mirror`] writes it in the language that imports it.
//!
//! A [`Members`] says what it holds, and whether it can hold more. A name that the code decides
//! in a way that is not certain stays a member with no declaration, so that it hides every other
//! declaration of its name. A member that only some builds have keeps its declaration and says
//! that it is optional: it counts where nothing else can have its name.

mod builds;
mod collect;
mod table;
mod walk;

use std::collections::BTreeMap;

use scippy_model::ProjectRelativePath;

pub(crate) use builds::{Build, Naming, builds};
pub(crate) use collect::{CodeExports, collect};
pub(crate) use table::{ExportTable, RawExports};
pub(crate) use walk::modules;

/// A declaration of a file, by the place of its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub path: ProjectRelativePath,
    pub at: u32,
}

/// One module that a build of the project makes.
#[derive(Clone, Debug)]
pub struct Native {
    /// The parts of the name that imports the module.
    pub name: Vec<String>,
    /// The folder of the manifest that names the module.
    pub home: String,
    /// The folder that the manifest names for the packages of the importing language.
    pub source: Option<String>,
    /// The declaration of the module.
    pub at: Option<Site>,
    pub root: Members,
    /// The classes that the members and the results name, by their place in this list.
    pub classes: Vec<Class>,
}

/// The names of a module or of a class.
#[derive(Clone, Debug, Default)]
pub struct Members {
    pub names: BTreeMap<String, Member>,
    /// The code can give more names than these, or other ones.
    pub open: bool,
}

/// What stands behind one name.
#[derive(Clone, Debug)]
pub struct Member {
    /// `None`: the name has no declaration that is certain.
    pub at: Option<Site>,
    pub item: Item,
    /// Only some builds have the member.
    pub optional: bool,
}

#[derive(Clone, Debug)]
pub enum Item {
    /// The name is there, and nothing more is certain.
    Opaque,
    Module(Members),
    /// A class, by its place in [`Native::classes`].
    Class(usize),
    Function {
        form: Form,
        result: Option<Shape>,
    },
    Value(Option<Shape>),
}

/// How a function is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// A function of a module.
    Plain,
    Method,
    Static,
    Class,
    Property,
}

/// The type of a value, as far as it names a class of the module.
#[derive(Clone, Debug)]
pub enum Shape {
    Class(usize),
    Optional(Box<Shape>),
    List(Box<Shape>),
    Tuple(Vec<Shape>),
}

#[derive(Clone, Debug)]
pub struct Class {
    /// The name that the class gives itself.
    pub name: String,
    pub at: Option<Site>,
    /// The base classes, by their place in [`Native::classes`].
    pub bases: Vec<usize>,
    /// The declaration that builds an instance.
    pub constructor: Option<Member>,
    /// `open` when the class can have members that are not here, or a base that is not here.
    pub members: Members,
}

impl Members {
    /// Add a name. Two declarations or registrations of one name make neither one certain,
    /// whatever their conditions.
    pub(crate) fn add(&mut self, name: String, member: Member) {
        match self.names.get_mut(&name) {
            None => {
                self.names.insert(name, member);
            }
            Some(have) => have.hide(member.optional),
        }
    }

    /// The name is there, and no declaration of it is certain.
    pub(crate) fn hide_name(&mut self, name: String, optional: bool) {
        match self.names.get_mut(&name) {
            Some(have) => have.hide(optional),
            None => {
                let opaque = Member {
                    at: None,
                    item: Item::Opaque,
                    optional,
                };
                self.names.insert(name, opaque);
            }
        }
    }
}

impl Member {
    fn hide(&mut self, optional: bool) {
        self.optional &= optional;
        self.at = None;
        self.item = Item::Opaque;
    }
}
