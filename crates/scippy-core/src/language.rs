//! The contract between the core and a language pack.
//!
//! A pack says which files it takes. It prepares once for a project, and then it analyzes all of
//! its files at once. It returns the declarations of each file, and what each reference names.
//! A reference names a declaration by its position in the output, so nothing compares text or
//! spans to find it again.
//!
//! The core never reads the syntax of a language. It asks the pack for each language decision:
//! the targets of a reference, and the symbol of a declaration (see [`ProjectModel`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use scippy_engine::{Mirror, Native, Site};
use scippy_model::{
    DeclKind, Descriptor, Diagnostic, Digests, IdentityFamily, InputLoss, InputProblem,
    OutlineRecord, Package, ProjectRelativePath, ReferenceKind, Scope, SymbolKind,
};

use crate::error::PrepareError;
use crate::project::{InputLimits, ProjectFile};

/// A language pack. The command line has a fixed list of them.
pub trait LanguagePack: Send + Sync {
    /// Short stable identifier, for example `python`.
    fn id(&self) -> &str;
    /// The identity family of the entities of this pack. The identity store binds the entities of
    /// each family with the rules of that family. The default is [`IdentityFamily::Code`].
    fn identity_family(&self) -> IdentityFamily {
        IdentityFamily::Code
    }
    /// The SCIP language name written to `Document.language`, for example `Python`.
    fn scip_language(&self) -> &str;
    /// Return true when this pack owns the file. `path` is the file name only.
    fn accepts(&self, path: &Path) -> bool;
    /// Say whether the ignore files of a project hide the files of this pack. The setting
    /// `code.ignore_files` of a project turns this on for every pack. The default is no.
    fn ignore_files_by_default(&self) -> bool {
        false
    }
    /// Parse the settings of the pack, once: `settings` is the table of `scippy.toml` with the id
    /// of the pack, empty when there is none.
    ///
    /// The core calls this for every pack before discovery, also when discovery later finds no
    /// file that the pack accepts. A malformed required configuration returns [`PrepareError`],
    /// and the run fails before it reads or writes any output.
    fn prepare(&self, settings: &toml::Table) -> Result<Box<dyn PreparedPack>, PrepareError>;
}

/// A pack that is ready for one project. It owns the parsed settings, so discovery and analysis
/// see one configuration.
pub trait PreparedPack: Send + Sync {
    /// Say whether the name rules of the pack hide a file or a folder from the walk of the
    /// project. `path` is relative to the project root. The rules of one pack hide nothing from
    /// the others. A hidden folder hides all that is in it, and the walk asks no more about that.
    /// The walk asks for a folder before its content.
    fn hides(&self, path: &str) -> bool {
        let _ = path;
        false
    }
    /// The input limits that suit the files of this pack. They apply where the user sets none,
    /// and they do not change the limits of another pack. The default is none.
    fn input_limits(&self) -> Option<InputLimits> {
        None
    }
    /// The file name of the manifest at the project root, such as `pyproject.toml`. The run
    /// records it as an input also when it does not exist, because its later appearance changes
    /// the facts. The default is none.
    fn root_manifest(&self) -> Option<&str> {
        None
    }
    /// The manifests among `files` that the pack reads, such as every `pyproject.toml` of the
    /// project. The core reads each one once, and records it as an input of the run. The default
    /// is none.
    fn manifest_files(&self, files: &[ProjectFile]) -> Vec<ProjectRelativePath> {
        let _ = files;
        Vec::new()
    }
    /// Build the project model. `files` lists every file that the pack owns, also a file that the
    /// model shadows. A manifest that the pack cannot use is lost input: report it with `lose`.
    fn project_model(
        &self,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
        lose: &mut dyn FnMut(InputProblem),
    ) -> Box<dyn ProjectModel>;
    /// Find the declarations and resolve the references of the project.
    fn analyze(&self, input: &PackInput) -> PackOutput;
    /// The code of the pack can give native modules to another pack. Such a pack runs before
    /// the packs that import them. The default is that it cannot.
    fn builds_natives(&self) -> bool {
        false
    }
    /// The files that stand for these native modules in the language of the pack. `files` lists
    /// its sources. The default is none.
    fn mirrors(&self, natives: &[Native], files: &[ProjectRelativePath]) -> Vec<Mirror> {
        let _ = (natives, files);
        Vec::new()
    }
}

/// The pack's view of one project: the package, the shadowed files, and the symbols.
pub trait ProjectModel: Send + Sync {
    /// The package of the symbols. The request can replace the name and the version.
    fn package(&self) -> Package;

    /// Name the file that shadows this file, when the language lets another file win.
    ///
    /// The core skips a shadowed file, because no import can reach it and its symbols would
    /// collide with the symbols of the winner. It raises a warning that names the winner.
    /// The default shadows nothing.
    fn shadowed_by(&self, path: &ProjectRelativePath) -> Option<ProjectRelativePath> {
        let _ = path;
        None
    }

    /// The identity of the module that a document defines. It needs a global reach. The
    /// documents of one unit give one identity: they define one module.
    ///
    /// Return `None` when the document has no module name, for example a package file at the
    /// project root. The module then has no symbol.
    fn module_identity(&self, document: &PackDocument) -> Option<Identity>;

    /// Assign an identity to a declaration.
    ///
    /// `scopes` lists the enclosing declarations from the outermost to the innermost.
    /// `siblings` lists the other declarations of the same name that the same innermost
    /// container holds directly, each kind once, in source order. A language can let a later
    /// binding share the entity of an earlier one, for example a variable that rebinds a
    /// parameter.
    fn identity(
        &self,
        document: &PackDocument,
        scopes: &[Scope],
        declaration: &Scope,
        siblings: &[Scope],
    ) -> Identity;

    /// Say whether [`ProjectModel::identity`] reads `siblings`.
    ///
    /// The core builds the list of siblings for each declaration. A language that ignores
    /// `siblings` returns `false`, and `identity` then gets an empty list. The default is `true`.
    fn reads_siblings(&self) -> bool {
        true
    }
}

/// How far a symbol is visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Other documents can address the symbol. It becomes a global SCIP symbol.
    Global,
    /// Only the document that declares it can address the symbol.
    /// It becomes a `local` SCIP symbol.
    Document,
}

/// The identity that a pack assigns to a declaration.
///
/// Two declarations with the same `reach` and the same `descriptors` in one document
/// declare one entity. Python rebinding is an example. They share one symbol.
#[derive(Clone, Debug)]
pub struct Identity {
    pub reach: Reach,
    /// The full descriptor path. For a `Document` reach it is only a key.
    pub descriptors: Vec<Descriptor>,
    pub kind: SymbolKind,
    pub display_name: String,
}

/// The identity of an entity that no file of the project declares, such as a builtin, a module of
/// a library, or a tag.
#[derive(Clone, Debug)]
pub struct OutsideIdentity {
    pub package: Package,
    pub descriptors: Vec<Descriptor>,
    pub kind: SymbolKind,
    pub display_name: String,
}

/// A file that the core read for a pack.
#[derive(Clone, Debug)]
pub struct SourceText {
    pub path: ProjectRelativePath,
    /// The text that the run read once. Every stage of the run shares it.
    pub text: Arc<str>,
}

/// A manifest that the core read for a pack, such as `pyproject.toml`.
#[derive(Clone, Debug)]
pub struct Manifest {
    pub path: ProjectRelativePath,
    pub text: String,
}

/// What the core gives a pack.
pub struct PackInput<'a> {
    /// The files that the pack accepts and that the core could read, in walk order.
    pub sources: &'a [SourceText],
    /// The manifests that the pack named and that the core could read.
    pub manifests: &'a [Manifest],
    /// The native modules of other packs, as sources that no disk holds.
    pub mirrors: &'a [Mirror],
    /// The losses that the run already reported for the pack, such as a manifest that the project
    /// model could not use. The pack reports no loss twice.
    pub reported: &'a [InputLoss],
}

/// What a pack gives back.
#[derive(Debug, Default)]
pub struct PackOutput {
    pub documents: Vec<PackDocument>,
    /// The entities that no document declares and that a reference names.
    pub outside: Vec<OutsideIdentity>,
    /// The native modules that the code of the pack builds.
    pub natives: Vec<Native>,
    pub diagnostics: Vec<Diagnostic>,
    /// The input that the pack lost, such as a file with a syntax error.
    /// [`PackOutput::lose`] is the only way to add one: the loss and its diagnostic go together.
    losses: Vec<InputLoss>,
}

impl PackOutput {
    /// Record input that the pack lost. The diagnostic and the loss of `problem` both go into
    /// the output.
    pub fn lose(&mut self, problem: InputProblem) {
        let (diagnostic, loss) = problem.into_parts();
        self.diagnostics.push(diagnostic);
        self.losses.push(loss);
    }

    pub(crate) fn take_losses(&mut self) -> Vec<InputLoss> {
        std::mem::take(&mut self.losses)
    }
}

/// The facts of one file. Every document has a module, which spans the file.
#[derive(Clone, Debug)]
pub struct PackDocument {
    pub path: ProjectRelativePath,
    /// The document is a mirror: it declares nothing of its own, and it has no file and no
    /// reference. Each of its declarations stands for a declaration of another pack.
    pub mirror: Option<MirrorSites>,
    /// The facts that the identity store needs, for the document itself.
    pub outline: Option<OutlineRecord>,
    /// The unit of the document, when the language lets several files share their top-level
    /// names. A declaration in two documents of a unit is one entity.
    pub unit: Option<PackUnit>,
    /// Other names that a link can use for the document, such as the aliases of a note.
    pub names: Vec<String>,
    pub declarations: Vec<PackDeclaration>,
    /// The extents of the nodes that hold declarations and have no name, such as a lambda, in
    /// bytes. The project model sees the declarations inside as inside an anonymous scope.
    pub scopes: Vec<(u32, u32)>,
    /// The extents of the nodes that hold the parts of a type and declare no type themselves,
    /// with a name for each, such as a block that adds methods to a type. The project model sees
    /// the declarations inside as inside a class of that name.
    pub named_scopes: Vec<((u32, u32), String)>,
    pub references: Vec<PackReference>,
    /// The links to files. The core finds their targets among the documents of every pack.
    pub links: Vec<PackLink>,
}

impl PackDocument {
    /// A document without facts.
    pub fn new(path: ProjectRelativePath) -> Self {
        Self {
            path,
            mirror: None,
            outline: None,
            unit: None,
            names: Vec::new(),
            declarations: Vec::new(),
            scopes: Vec::new(),
            named_scopes: Vec::new(),
            references: Vec::new(),
            links: Vec::new(),
        }
    }
}

/// What the declarations of a mirror stand for.
#[derive(Clone, Debug, Default)]
pub struct MirrorSites {
    /// The declaration of the module.
    pub module: Option<Site>,
    /// By the start of the name of a declaration of the document.
    pub names: HashMap<u32, Site>,
}

/// The files that share their top-level names, as one of its documents sees them.
#[derive(Clone, Debug)]
pub struct PackUnit {
    /// The position of the first document of the unit in the output. It stands for the unit.
    pub first: usize,
    /// The name that this document gives the unit, with the span where it writes it.
    pub name: Option<((u32, u32), String)>,
    /// What tells the symbols of this unit from those of the main unit of its folder. `None` for
    /// the main unit.
    pub apart: Option<String>,
}

/// The type of a declaration that stands outside the body of its type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The position of the document and of the declaration in it.
    Declared(usize, usize),
    /// The name as the declaration writes it, when no one type has it. So the member is never
    /// taken for a declaration outside every type, and its symbol stays when the type comes back.
    Written(String),
}

/// A declaration that a pack found. Each span is in bytes of the file.
#[derive(Clone, Debug)]
pub struct PackDeclaration {
    /// The span of the declared name.
    pub span: (u32, u32),
    /// The name that the project model sees. The pack makes it unique inside its document.
    pub name: String,
    pub kind: DeclKind,
    /// The span of the whole declaration. The project model sees the declarations inside this
    /// span as inside this one: a class holds its methods.
    pub whole: (u32, u32),
    /// The span that a summary of the declaration covers. A section covers its heading line and
    /// its body, and a function starts at its first decorator.
    pub summary: (u32, u32),
    /// The span of the body. A section has the text after its heading line.
    pub body: Option<(u32, u32)>,
    pub digests: Option<Digests>,
    /// The facts that the identity store needs, for a section or a block id.
    pub outline: Option<OutlineRecord>,
    /// The type that the declaration is a member of, when it stands outside the body of the
    /// type. The declaration then is inside that type, and not inside what holds its text.
    pub owner: Option<Owner>,
    /// The declaration is local to a part of its document, and this number names its binding: the
    /// declarations with one number are one symbol, and any other is another symbol, also with the
    /// same name in the same function. `None`: the project model decides the reach.
    pub local: Option<u32>,
    /// The method of an interface that this method implements, as its document and its position
    /// in the declarations of that document.
    pub implements: Option<(usize, usize)>,
}

impl PackDeclaration {
    /// A declaration that is its name only.
    pub fn new(kind: DeclKind, name: impl Into<String>, span: (u32, u32)) -> Self {
        Self {
            span,
            name: name.into(),
            kind,
            whole: span,
            summary: span,
            body: None,
            digests: None,
            outline: None,
            owner: None,
            local: None,
            implements: None,
        }
    }
}

/// What a reference names. Each number is a position in the [`PackOutput`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PackTarget {
    Declaration {
        document: usize,
        declaration: usize,
    },
    /// The module of a document.
    Module(usize),
    /// An entry of [`PackOutput::outside`].
    Outside(usize),
}

/// A reference that a pack found, with every target that it can name.
///
/// Targets with one symbol make a resolved reference. Targets with several symbols make an
/// ambiguous one. No target makes an unresolved one.
#[derive(Clone, Debug)]
pub struct PackReference {
    pub span: (u32, u32),
    /// The reference names an imported symbol, in an import statement.
    pub import: bool,
    pub targets: Vec<PackTarget>,
    /// Why the pack found no target, as the stable code of the reason. `None`: the pack gives no
    /// reason, and an unresolved reference then has the reason `no-path`.
    pub reason: Option<&'static str>,
    /// How the reference names its target in the source. `None`: the pack does not say.
    pub kind: Option<ReferenceKind>,
    /// The reference names a supertype in the head of a class: the position of that class in the
    /// declarations of the document.
    pub supertype_of: Option<usize>,
    /// The reference names an interface in the head of a block that implements it: the type that
    /// so implements it, as its document and its position in the declarations of that document.
    pub implementer: Option<(usize, usize)>,
    /// The object before the name has several types, and each target is the member of one of them.
    /// `false`: several targets compete, and the pack does not say which one is right.
    pub union: bool,
    /// The choice between the targets needs the order of a class that has none.
    pub unordered: bool,
    /// The name declares one thing and reads another one, such as a field that names its type.
    /// A reference at the name of a declaration otherwise names that declaration.
    pub beside_declaration: bool,
}

impl PackReference {
    /// A reference that uses its targets.
    pub fn new(span: (u32, u32), targets: Vec<PackTarget>) -> Self {
        Self {
            span,
            import: false,
            targets,
            reason: None,
            kind: None,
            supertype_of: None,
            implementer: None,
            union: false,
            unordered: false,
            beside_declaration: false,
        }
    }
}

/// A link from a document to a file of the project, or to a place in it.
#[derive(Clone, Debug)]
pub struct PackLink {
    /// The span of the whole link.
    pub span: (u32, u32),
    /// The link shows the content of its target.
    pub embed: bool,
    pub style: LinkStyle,
    /// The path or the name, without the place. It is empty for a link to its own document.
    pub path: String,
    pub place: LinkPlace,
    /// The text that a reader sees for the link: the whole link.
    pub label: String,
}

/// How a link names its file. The style decides where the core looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkStyle {
    /// `[[Note]]`: a path, else the name or an alias of a document anywhere in the project.
    Wiki,
    /// `[text](path)`: a path next to the document, else from the project root.
    Markdown,
    /// A path in plain text. It is a guess: when no file matches, the path is text, and the facts
    /// hold no reference for it. When the file exists and the place in it does not, the link is
    /// missing.
    Mention,
}

impl LinkStyle {
    /// The stable text.
    pub fn code(self) -> &'static str {
        match self {
            Self::Wiki => "wikilink",
            Self::Markdown => "markdown",
            Self::Mention => "code-path",
        }
    }
}

/// The place in the file that a link names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkPlace {
    File,
    /// A line, from 1.
    Line(u32),
    /// A heading, a block id (`^id`), or the name of a declaration.
    Anchor(String),
    /// The names of a declaration and its containers, from the outside to the inside.
    Name(Vec<String>),
}
