//! The outcome of a reference: one of three, never a string in place of a type.

use scippy_model::Candidates;

use crate::facts::{LocalDef, RefIndex};
use crate::inventory::FileId;

/// A declaration of a file of an inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DefId {
    pub(crate) file: FileId,
    pub(crate) local: LocalDef,
}

impl DefId {
    pub fn file(self) -> FileId {
        self.file
    }

    pub fn local(self) -> LocalDef {
        self.local
    }
}

/// One entity. The code can declare it at several sites, such as a variable that two branches
/// assign. It has at least one site, and the sites are in file order and without repeats.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entity(Vec<DefId>);

impl Entity {
    /// The entity with these sites, or `None` for no site.
    pub(crate) fn new(mut sites: Vec<DefId>) -> Option<Self> {
        sites.sort();
        sites.dedup();
        (!sites.is_empty()).then_some(Self(sites))
    }

    pub fn sites(&self) -> &[DefId] {
        &self.0
    }
}

/// What a resolved reference names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Entity(Entity),
    /// A module or a package, by the file that holds it.
    Module(FileId),
    /// A name that the pack lists as built in.
    Builtin,
}

/// Why a reference has no target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// No declaration binds the name where the code uses it.
    NoBinding,
    /// A star import can bind the name, and the engine does not follow it.
    GlobImportInFile,
    /// The imports of the names form a loop.
    ImportCycle,
    /// The module lies outside the project, and the pack names it.
    ExternalModule,
    /// No step of the lookup finds the module.
    ModuleNotFound,
    /// The module holds no such name.
    NameNotInModule,
    /// The text before the dot has no written type.
    ReceiverUnknown,
    /// The text before the dot has several types, and one is a module.
    ModuleInUnion,
    /// A base class outside the project can hold the member.
    MemberMayBeInExternalBase,
    /// The type of the object has no such member.
    MemberNotFound,
    /// The name after a dot, with no object that the code writes.
    NoObject,
    /// A named argument names no parameter that the callee declares.
    KeywordNotAParameter,
    /// A member of the holding class, outside any class.
    OwnMemberOutsideClass,
    /// A member of the holding class that no class of the project declares.
    OwnMemberNotFound,
    /// A member of the holding class that an external base class can hold.
    OwnMemberMayBeInExternalBase,
    /// The written types chain deeper than the engine follows.
    TooDeep,
}

impl Reason {
    /// The stable text of the reason.
    pub fn code(self) -> &'static str {
        match self {
            Self::NoBinding => "no-binding",
            Self::GlobImportInFile => "glob-import-in-file",
            Self::ImportCycle => "import-cycle",
            Self::ExternalModule => "external-module",
            Self::ModuleNotFound => "module-not-found",
            Self::NameNotInModule => "name-not-in-module",
            Self::ReceiverUnknown => "receiver-unknown",
            Self::ModuleInUnion => "module-in-union",
            Self::MemberMayBeInExternalBase => "member-may-be-in-external-base",
            Self::MemberNotFound => "member-not-found",
            Self::NoObject => "no-object",
            Self::KeywordNotAParameter => "keyword-not-a-parameter",
            Self::OwnMemberOutsideClass => "own-member-outside-class",
            Self::OwnMemberNotFound => "own-member-not-found",
            Self::OwnMemberMayBeInExternalBase => "own-member-may-be-in-external-base",
            Self::TooDeep => "too-deep",
        }
    }
}

impl Entity {
    pub(crate) fn of(site: DefId) -> Self {
        Self(vec![site])
    }
}

/// The one outcome of a reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Resolved(Target),
    /// Two or more entities could be the target, and the code does not choose.
    Ambiguous(Candidates<Entity>),
    Unresolved(Reason),
}

/// How the engine reached an outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Route {
    /// A declaration that the scope rules show.
    Scope,
    /// A name that an import binds.
    Import,
    /// A module path, or a name inside a module.
    Module,
    /// A member of the class that holds the code, named through the value that holds the instance.
    OwnMember,
    /// A member that the written type of the object gives.
    Typed,
    /// The name of a keyword argument.
    Keyword,
    /// A name that a star import brings.
    Glob,
    /// A segment of a module path.
    Segment,
    /// A name that the pack lists as built in.
    Builtin,
}

impl Route {
    /// The stable text of the route.
    pub fn code(self) -> &'static str {
        match self {
            Self::Scope => "scope",
            Self::Import => "import",
            Self::Module => "module",
            Self::OwnMember => "own-member",
            Self::Typed => "typed",
            Self::Keyword => "keyword",
            Self::Glob => "glob",
            Self::Segment => "segment",
            Self::Builtin => "builtin",
        }
    }
}

/// A reference and its outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linked {
    pub(crate) reference: RefIndex,
    pub(crate) outcome: Outcome,
    pub(crate) route: Option<Route>,
}

impl Linked {
    pub fn reference(&self) -> RefIndex {
        self.reference
    }

    pub fn outcome(&self) -> &Outcome {
        &self.outcome
    }

    /// The mechanism that decided the outcome. A reference that no mechanism reached has none.
    pub fn route(&self) -> Option<Route> {
        self.route
    }
}

impl Outcome {
    pub(crate) fn no(reason: Reason) -> Self {
        Self::Unresolved(reason)
    }

    pub(crate) fn module(file: FileId) -> Self {
        Self::Resolved(Target::Module(file))
    }

    pub(crate) fn sites(sites: Vec<DefId>) -> Option<Self> {
        Entity::new(sites).map(|e| Self::Resolved(Target::Entity(e)))
    }
}
