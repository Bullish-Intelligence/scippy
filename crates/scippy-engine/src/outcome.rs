//! The outcome of a reference: one of three, never a string in place of a type.

use std::collections::BTreeMap;

use scippy_model::{Candidates, DeclKind};

use crate::facts::{LocalDef, RefIndex, ScopeId};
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

/// A declaration with what decides whether it belongs to the same entity as another one.
#[derive(Clone, Copy)]
pub(crate) struct Site<'a> {
    pub id: DefId,
    /// The file that the scope belongs to. The root scope of all files of a unit is one scope,
    /// which belongs to the unit.
    pub home: FileId,
    pub scope: ScopeId,
    pub name: &'a str,
    pub namespace: u8,
    /// The type that a declaration outside a body names: two types of one scope can each have a
    /// member of one name.
    pub of: Option<&'a str>,
}

/// Sites that are not the declarations of one name in one scope.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NotOneEntity;

/// One entity: the declarations of one name in one scope. The code can declare it at several
/// sites, such as a variable that two branches assign, or a name that two files of a unit declare
/// because a build takes one of them. It has at least one site, and the sites are in file order
/// and without repeats. Declarations of one name in two scopes are two entities, and so are those
/// of two files that are no one unit.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entity(Vec<DefId>);

impl Entity {
    /// The entity with these sites. The constructor refuses no site, and sites that do not
    /// share a scope and a name.
    pub(crate) fn new(sites: &[Site<'_>]) -> Result<Self, NotOneEntity> {
        let first = sites.first().ok_or(NotOneEntity)?;
        let alike = |s: &Site<'_>| {
            s.home == first.home
                && s.scope == first.scope
                && s.name == first.name
                && s.namespace == first.namespace
                && s.of == first.of
        };
        if !sites.iter().all(alike) {
            return Err(NotOneEntity);
        }
        let mut ids: Vec<DefId> = sites.iter().map(|s| s.id).collect();
        ids.sort();
        ids.dedup();
        Ok(Self(ids))
    }

    /// The entities of these sites: one for each scope and name.
    pub(crate) fn group(sites: &[Site<'_>]) -> Vec<Self> {
        // Most lists are of one scope and name, and need no map.
        if let Ok(one) = Self::new(sites) {
            return vec![one];
        }
        let mut parts: BTreeMap<_, Vec<Site<'_>>> = BTreeMap::new();
        for site in sites {
            parts
                .entry((site.home, site.scope, site.of, site.name, site.namespace))
                .or_default()
                .push(*site);
        }
        parts
            .values()
            .filter_map(|part| Self::new(part).ok())
            .collect()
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
    /// A name that the pack lists as built in, with what it is.
    Builtin(DeclKind),
    /// A member of a built-in class: the class that declares it, and what the member is.
    BuiltinMember {
        class: String,
        kind: DeclKind,
    },
    /// A module, or a name in a module, that lies outside the project. The code names it in an
    /// import.
    Outside(Outside),
}

/// Whether the pack lists a module that lies outside the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Listing {
    /// The pack lists the module: it belongs to the library of the language.
    Listed,
    /// The pack does not list the module. No file or folder of the project has its first name.
    Unlisted,
}

/// A module that lies outside the project, or a name in it. The code names it in an import. The
/// engine does not know what the name is, so it does not say.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Outside {
    path: Vec<String>,
    name: Option<String>,
    listing: Listing,
    package: Option<(String, String)>,
}

impl Outside {
    pub(crate) fn new(path: Vec<String>, name: Option<String>, listing: Listing) -> Self {
        Self {
            path,
            name,
            listing,
            package: None,
        }
    }

    /// The same target, in the package that a manifest requires under this name and version.
    pub(crate) fn in_package(mut self, package: Option<(String, String)>) -> Self {
        self.package = package;
        self
    }

    /// The name `name` in the module, or the module itself.
    pub(crate) fn named(mut self, name: Option<String>) -> Self {
        self.name = name;
        self
    }

    /// The name and the version of the package that holds the module, when a manifest of the
    /// project requires it.
    pub fn package(&self) -> Option<(&str, &str)> {
        let (name, version) = self.package.as_ref()?;
        Some((name, version))
    }

    /// The names of the module path, from the outer to the inner one.
    pub fn path(&self) -> &[String] {
        &self.path
    }

    /// The name in the module. It is `None` when the target is the module itself.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn listing(&self) -> Listing {
        self.listing
    }

    /// The reason that an answer would give where it does not name the target. An outside
    /// target counts as this reason where it joins other answers.
    pub(crate) fn reason(&self) -> Reason {
        match self.listing {
            Listing::Listed => Reason::ExternalModule,
            Listing::Unlisted => Reason::ModuleNotFound,
        }
    }
}

/// Why a reference has no target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// No declaration binds the name where the code uses it.
    NoBinding,
    /// A star import can bind the name, and the engine does not follow it.
    GlobImportInFile,
    /// Some bindings of the name reach the project, and others lie outside it or fail. The
    /// engine does not present the project binding as the certain answer.
    PartlyOutside,
    /// The bindings of the name reach modules, or a module and a declaration, that differ, or
    /// built-in members that differ.
    ConflictingBindings,
    /// The base classes have no consistent order.
    NoClassOrder,
    /// The module lies outside the project, and the pack names it.
    ExternalModule,
    /// No step of the lookup finds the module.
    ModuleNotFound,
    /// The name is a folder of modules with no file of its own. It has no target.
    NamespaceFolder,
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
    /// The code does not say what the callee is, or the callee lies outside the project. A named
    /// argument cannot be matched with a parameter.
    CalleeUnknown,
    /// A parameter that collects the extra keyword arguments takes the named argument. The
    /// argument has no parameter of its own.
    KeywordCollected,
    /// A pure alias cycle reaches no target.
    Cyclic,
    /// A chain of written types or of base classes is longer than the engine follows.
    TooDeep,
}

impl Reason {
    /// The stable text of the reason.
    pub fn code(self) -> &'static str {
        match self {
            Self::NoBinding => "no-binding",
            Self::GlobImportInFile => "glob-import-in-file",
            Self::PartlyOutside => "partly-outside",
            Self::ConflictingBindings => "conflicting-bindings",
            Self::NoClassOrder => "no-class-order",
            Self::ExternalModule => "external-module",
            Self::ModuleNotFound => "module-not-found",
            Self::NamespaceFolder => "namespace-folder",
            Self::NameNotInModule => "name-not-in-module",
            Self::ReceiverUnknown => "receiver-unknown",
            Self::ModuleInUnion => "module-in-union",
            Self::MemberMayBeInExternalBase => "member-may-be-in-external-base",
            Self::MemberNotFound => "member-not-found",
            Self::NoObject => "no-object",
            Self::KeywordNotAParameter => "keyword-not-a-parameter",
            Self::CalleeUnknown => "callee-unknown",
            Self::KeywordCollected => "keyword-collected",
            Self::Cyclic => "cyclic",
            Self::TooDeep => "too-deep",
        }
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
    /// A member that the written type of the object gives.
    Typed,
    /// A member that several written types of the object give. The object has one of the types when
    /// the code runs, so each candidate is a target.
    Union,
    /// A member that several classes of a hierarchy declare, and the hierarchy has no consistent
    /// order. The candidates compete.
    Unordered,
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
            Self::Typed => "typed",
            Self::Union => "union",
            Self::Unordered => "unordered",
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
}
