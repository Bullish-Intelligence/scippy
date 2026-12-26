//! The contract between the core and a language pack.
//!
//! A pack supplies file routing and the SCIP language name.
//! A pack that supports indexing also supplies an [`Analysis`]:
//! - the grammar, the binding rules, and the optional builtins source of the resolver;
//! - one Tree-sitter query that marks declarations and import sites;
//! - the byte spans of the receiver expressions of a document;
//! - a project model that maps a file to resolver globals and a declaration to a symbol identity.
//!
//! The core never reads the syntax of a language. It runs the query, reads the capture names,
//! and asks the pack for every language decision: the project model and the receiver hook.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use scippy_model::{
    DeclKind, Diagnostic, IdentityFamily, InputLoss, InputProblem, OutlineRecord,
    ProjectRelativePath, ReferenceKind, Scope, SymbolKind,
};

use crate::error::PrepareError;
use crate::extract::BodyDigests;
use crate::identity::{Descriptor, Package};
use crate::project::{ExtraFile, InputLimits, ProjectFile};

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

/// The identity that a pack assigns to a declaration of an external asset.
///
/// An external asset is a source file that the pack supplies and the project does not own.
/// The builtins are an example. A symbol of an external asset has the package of the asset,
/// not the package of the project. The core writes the symbols that the project references
/// to `Index.external_symbols`.
#[derive(Clone, Debug)]
pub struct ExternalIdentity {
    pub package: Package,
    pub descriptors: Vec<Descriptor>,
    pub kind: SymbolKind,
    pub display_name: String,
}

/// The pack's view of one project. The core builds it once for each indexing run.
///
/// The model is the only channel from the manifests and from the list of paths into the output
/// of a shard. A shard reads the model through [`ProjectModel::dependencies`],
/// [`ProjectModel::provides`], [`ProjectModel::resolver_globals`], and
/// [`ProjectModel::shadowed_by`]. Root reuse (`IndexRequest::reuse_unchanged_roots`) fingerprints those
/// values for the shard and its dependency closure, and it does not hash the manifests or the
/// paths. A pack that lets a shard read a manifest or a path in another way breaks that rule.
/// It must then add the value to one of these methods.
pub trait ProjectModel: Send + Sync {
    /// The package that the project names in its manifest, when the pack found one.
    /// It replaces `default_package`. The request can still replace the name and the version.
    fn package(&self) -> Option<Package> {
        None
    }

    /// Name the file that shadows this file, when the language lets another file win.
    ///
    /// The core skips a shadowed file, because no import can reach it and its symbols would
    /// collide with the symbols of the winner. It raises a warning that names the winner.
    /// The default shadows nothing.
    fn shadowed_by(&self, path: &ProjectRelativePath) -> Option<ProjectRelativePath> {
        let _ = path;
        None
    }

    /// Assign an identity to the module that a document defines.
    ///
    /// The core asks once for each document that has a `@module` match. The identity needs a
    /// global reach and at least one descriptor. Return `None` when the document has no module
    /// name, for example a package file at the project root. The module then has no symbol.
    /// The default gives no module a symbol.
    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        let _ = path;
        None
    }

    /// Assign an identity to a declaration.
    ///
    /// `scopes` lists the enclosing declarations from the outermost to the innermost.
    /// `siblings` lists the other declarations that the same innermost container holds
    /// directly, in source order. A language can let a later binding share the entity of an
    /// earlier one, for example a variable that rebinds a parameter.
    fn identity(
        &self,
        path: &ProjectRelativePath,
        scopes: &[Scope],
        declaration: &Scope,
        siblings: &[Scope],
    ) -> Identity;

    /// Say whether [`ProjectModel::identity`] reads `siblings`.
    ///
    /// The core builds the list of siblings for each declaration, and a document with many
    /// declarations in one container makes that list quadratic. A language that ignores
    /// `siblings` returns `false`, and `identity` then gets an empty list. The default is `true`.
    fn reads_siblings(&self) -> bool {
        true
    }

    /// Say whether a reference can name a declaration.
    ///
    /// The reconciler asks for each candidate end that joins a declaration.
    /// It drops the end when the answer is no.
    /// A reference whose every joined end is refused has no target.
    /// - `reference` tells whether the reference is plain or a member.
    /// - `from` lists the declarations that enclose the reference, from the outermost to the
    ///   innermost. An enclosing declaration is a container: a class or a function.
    ///   A reference in a parameter list or in a base class list counts as inside its container.
    /// - `scopes` lists the declarations that enclose the target, in the same order.
    /// - `declaration` is the target.
    ///
    /// The default accepts every declaration.
    fn accepts_target(
        &self,
        reference: ReferenceKind,
        from: &[Scope],
        scopes: &[Scope],
        declaration: &Scope,
    ) -> bool {
        let _ = (reference, from, scopes, declaration);
        true
    }

    /// Assign an identity to a declaration of an external asset, such as the builtins.
    ///
    /// `asset` is the name that the resolver gives to the asset.
    /// `scopes` lists the enclosing declarations from the outermost to the innermost.
    /// Return `None` when other code cannot address the declaration.
    /// The default gives no identity, so references into an asset stay unresolved.
    fn external_identity(
        &self,
        asset: &str,
        scopes: &[Scope],
        declaration: &Scope,
    ) -> Option<ExternalIdentity> {
        let _ = (asset, scopes, declaration);
        None
    }

    /// The shards whose code the files of `shard` import, such as the declared dependencies of
    /// a code repository. `shard` is `""` for the files outside every shard.
    ///
    /// The core loads the files that each dependency provides into the binding engine of
    /// `shard`, for resolution only. It follows the dependencies of a dependency too. A loaded
    /// file adds no document and no occurrence. The default is no dependency.
    fn dependencies(&self, shard: &str) -> Vec<String> {
        let _ = shard;
        Vec::new()
    }

    /// Say whether a dependent shard loads this file of a dependency.
    /// A package provides its importable code, not its tests or its scripts.
    /// The default is every file.
    fn provides(&self, path: &ProjectRelativePath) -> bool {
        let _ = path;
        true
    }
}

/// The manifest of the project root or of a shard, such as `pyproject.toml`.
#[derive(Clone, Debug)]
pub struct Manifest {
    /// The folder that holds the manifest. The project root is `""`.
    pub folder: String,
    pub text: String,
    /// The aliases that the vault declares for this folder: `(dependency name, root folder)`.
    /// An alias names the root that a dependency name means, even when other roots share the
    /// name. A pack matches the name in the form that it uses for dependency names.
    pub aliases: Vec<(String, String)>,
}

/// A language pack. The CLI registers packs in a static list.
///
/// Every pack routes files. A pack that also gives an [`Engine`] gets real indexing.
/// A pack without an engine is a stub. The core skips its files and says so in a diagnostic.
/// A grammar alone does not make a language supported.
pub trait LanguagePack: Send + Sync {
    /// Short stable identifier, for example `python`.
    fn id(&self) -> &'static str;
    /// The identity family of the entities of this pack. The metalayer binds the entities of
    /// each family with the rules of that family. The default is [`IdentityFamily::Code`].
    fn identity_family(&self) -> IdentityFamily {
        IdentityFamily::Code
    }
    /// The SCIP language name written to `Document.language`, for example `Python`.
    fn scip_language(&self) -> &'static str;
    /// Return true when this pack owns the file. `path` is the file name only.
    fn accepts(&self, path: &Path) -> bool;
    /// The engine that indexes the files of this pack. `None` when the pack does not support
    /// indexing yet.
    fn engine(&self) -> Option<Engine<'_>> {
        None
    }
    /// Say whether the pack takes part in an indexing run for the project at `root`.
    /// A pack that is not enabled claims no file. The default is yes.
    fn enabled(&self, root: &Path) -> bool {
        let _ = root;
        true
    }
    /// Read and parse the configuration of the pack for the project at `root`, once.
    ///
    /// The core calls this for every enabled pack before discovery, also when discovery later
    /// finds no file that the pack accepts. A malformed required configuration returns
    /// [`PrepareError`], and the run fails before it reads or writes any output. The returned
    /// [`PreparedPack`] owns the parsed settings for discovery and for analysis.
    /// The default pack has no configuration.
    fn prepare(&self, root: &Path, mode: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        let _ = (root, mode);
        Ok(Box::new(Unconfigured))
    }
}

/// A pack with the configuration of one run already read. It owns the parsed settings.
///
/// The core builds one for each enabled pack before discovery. Every method answers from the
/// settings that [`LanguagePack::prepare`] parsed, so discovery and analysis see one
/// configuration. The default of each method changes nothing.
pub trait PreparedPack: Send + Sync {
    /// Rules for the walk of the project root.
    /// With [`RootMode::ProjectOnly`], the rules must not depend on an extra root.
    fn walk_rules(&self) -> WalkRules {
        WalkRules::default()
    }
    /// Files outside the project root that belong to the project, such as the code
    /// repositories of a notes workspace. The default is none. The core adds each one to the
    /// walk under its virtual path and routes it to a pack like any other file.
    /// The core does not call this method with [`RootMode::ProjectOnly`]. With
    /// [`RootMode::LinksOnly`], the core routes each file to a native pack only.
    fn extra_files(&self) -> ExtraFiles {
        ExtraFiles::default()
    }
    /// The configuration files that change the facts of this project, such as `tsconfig.json`
    /// or the vault settings. A path is relative to the project root, or absolute. The default
    /// is none. The core hashes each file at the start of a run, and the metalayer stores the
    /// hashes in its input manifest. A file that does not exist counts too: when it appears,
    /// the input changes. The core adds the manifests that [`Analysis::manifest_name`] names
    /// by itself. With [`RootMode::ProjectOnly`], list no file that only an extra root needs.
    fn support_inputs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// The input limits that suit the files of this pack. The command-line tool uses them for a
    /// limit that the user did not set. They do not change the limits of another pack. The
    /// default is none.
    /// With [`RootMode::ProjectOnly`], the limits do not depend on an extra root.
    fn input_limits(&self) -> Option<InputLimits> {
        None
    }
    /// Analyze the project with the prepared settings: find the declarations and resolve the
    /// references. Only a pack with [`Engine::Native`] implements this.
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        let _ = input;
        NativeOutput::default()
    }
    /// The manifests among `files` that [`PreparedPack::analyze`] reads, such as every
    /// `pyproject.toml` of the project. The core reads each one once, hashes it as a support
    /// input, and gives its text in [`NativeInput::manifests`]. The default is none.
    fn manifest_files(&self, files: &[ProjectFile]) -> Vec<ProjectRelativePath> {
        let _ = files;
        Vec::new()
    }
}

/// The prepared form of a pack that has no configuration.
struct Unconfigured;

impl PreparedPack for Unconfigured {}

/// Which roots of a project a run reads.
///
/// A pack can name extra roots: the code repositories of a notes workspace. In
/// [`RootMode::ProjectOnly`], the run reads the project root and nothing else. A pack then
/// ignores every source of an extra root. The vault rules of the project root still apply.
/// In [`RootMode::LinksOnly`], the packs still name the extra roots, but only a native pack
/// reads their files. A pack with a binding engine indexes the project root alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RootMode {
    /// The project root and the extra roots that the packs name.
    #[default]
    All,
    /// The project root only.
    ProjectOnly,
    /// The project root is indexed. The extra roots are link targets: the file lists of the
    /// roots take part in link resolution, and no stack-graph pack parses a file of a root.
    LinksOnly,
}

impl RootMode {
    /// The mode of a run from both flags. The flags exclude each other: `None` when both are set.
    pub fn from_flags(project_root_only: bool, roots_links_only: bool) -> Option<Self> {
        match (project_root_only, roots_links_only) {
            (true, true) => None,
            (true, false) => Some(Self::ProjectOnly),
            (false, true) => Some(Self::LinksOnly),
            (false, false) => Some(Self::All),
        }
    }

    pub fn is_project_only(self) -> bool {
        self == Self::ProjectOnly
    }

    pub fn is_links_only(self) -> bool {
        self == Self::LinksOnly
    }
}

/// An explicit alias from a dependency name to a root. It settles a name that two roots share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencyAlias {
    /// The root that declares the alias. The alias applies to the dependencies of this root.
    pub declaring: String,
    /// The dependency name, as written in the vault.
    pub name: String,
    /// The root that the name means.
    pub target: String,
}

/// What [`PreparedPack::extra_files`] gives back.
#[derive(Default)]
pub struct ExtraFiles {
    pub files: Vec<ExtraFile>,
    /// The aliases from a dependency name to a root.
    pub aliases: Vec<DependencyAlias>,
    pub diagnostics: Vec<Diagnostic>,
    /// The virtual folders that hold independent code, such as the code repositories of a
    /// notes workspace. Code in one folder refers to code in another only through the
    /// dependencies that [`ProjectModel::dependencies`] names.
    /// The core resolves the files of each folder with a binding engine of its own and frees
    /// the engine before the next folder. The peak memory then follows the largest folder.
    pub shards: Vec<ProjectRelativePath>,
    /// The input that the pack lost while it listed the files, such as a root that it cannot list.
    /// [`ExtraFiles::lose`] is the only way to add one: the loss and its diagnostic go together.
    losses: Vec<InputLoss>,
}

impl ExtraFiles {
    /// No file and no loss, and the virtual folders `shards`.
    pub fn with_shards(shards: Vec<ProjectRelativePath>) -> Self {
        Self {
            shards,
            ..Self::default()
        }
    }

    /// Record input that the pack lost while it listed the files. The diagnostic and the loss
    /// of `problem` both go into the result.
    pub fn lose(&mut self, problem: InputProblem) {
        let (diagnostic, loss) = problem.into_parts();
        self.diagnostics.push(diagnostic);
        self.losses.push(loss);
    }

    pub(crate) fn take_losses(&mut self) -> Vec<InputLoss> {
        std::mem::take(&mut self.losses)
    }
}

/// How a pack changes the walk of the project.
///
/// The walker never enters some directories, such as `node_modules`.
/// A pack can ask to enter such a directory, for its own files only.
#[derive(Default)]
pub struct WalkRules {
    /// Called with the project-relative path of a directory that the walker ignores by default.
    /// Return true to enter it. The pack then owns the files below it, and no other pack does.
    #[allow(clippy::type_complexity)]
    pub enter_ignored: Option<Box<dyn Fn(&str) -> bool + Send + Sync>>,
    /// Called with the project-relative path of each directory and file. Return true to hide it
    /// from every pack. The walker then neither enters the directory nor lists the file.
    #[allow(clippy::type_complexity)]
    pub hidden: Option<Box<dyn Fn(&str) -> bool + Send + Sync>>,
}

/// The engine that turns the files of a pack into facts.
pub enum Engine<'a> {
    /// The pack reads its own files and resolves its own references.
    /// It returns declarations and the targets of each reference. The core still joins the
    /// targets to declarations, assigns identities, and writes the index.
    Native(&'a dyn NativeAnalysis),
}

/// A file that the core read for a native pack.
#[derive(Clone, Debug)]
pub struct NativeSource {
    pub path: ProjectRelativePath,
    /// The text that the run read once. Every stage of the run shares it.
    pub text: std::sync::Arc<str>,
}

/// What the core gives a native pack.
pub struct NativeInput<'a> {
    pub root: &'a Path,
    /// Every regular file of the project that the walker saw, in walk order.
    pub files: &'a [ProjectFile],
    /// The files that the pack accepts and that the core could read, in walk order.
    pub sources: &'a [NativeSource],
    /// The manifests that [`PreparedPack::manifest_files`] names. The core read each one once and
    /// hashed it as a support input.
    pub manifests: &'a [NativeManifest<'a>],
    /// The losses that the core already reported for this run, such as a manifest that the
    /// project model could not use. The pack reports no loss twice.
    pub reported: &'a [InputLoss],
}

/// A manifest that the core read for a native pack.
#[derive(Clone, Debug)]
pub struct NativeManifest<'a> {
    pub path: ProjectRelativePath,
    pub text: &'a str,
}

/// How a reference occurrence reads its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceRole {
    Reference,
    /// The occurrence reads the content of the target, as an embed does.
    Read,
    /// The occurrence names an imported symbol, in an import statement.
    Import,
}

/// A declaration that a native pack found.
#[derive(Clone, Debug)]
pub struct NativeDeclaration {
    /// The span of the declared name, in bytes. It is the definition occurrence and the join key.
    pub span: (u32, u32),
    /// The name that the project model sees. The pack makes it unique inside its document.
    pub name: String,
    pub kind: DeclKind,
    /// The declaration is a second name of the module of its document, such as an alias.
    /// The symbol records a reference to the module.
    pub of_module: bool,
    /// The span of the whole declaration, in bytes. The project model sees the declarations
    /// inside this span as inside this one: a class holds its methods. `None`: the declaration
    /// holds none, and its span is the name.
    pub whole: Option<(u32, u32)>,
    /// The facts that the identity store needs, for a section or a block id.
    pub outline: Option<OutlineRecord>,
    /// The span that a summary of the declaration covers, in bytes. A section covers its heading
    /// line and its body. `None`: the site covers its `span`.
    pub extent: Option<(u32, u32)>,
    /// The span of the body of the declaration, in bytes. A section has the text after its
    /// heading line. `None`: the declaration has no body.
    pub body: Option<(u32, u32)>,
    /// The digests of the declaration. `None`: the declaration has no body.
    pub digests: Option<BodyDigests>,
    /// The declaration is local to a part of its document, and this number names its binding: the
    /// declarations with one number are one symbol, and any other is another symbol, also with the
    /// same name in the same function. `None`: the project model decides the reach.
    pub local: Option<u32>,
}

/// The target of a native reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeTarget {
    /// A declaration in a document of the project: the document and the span of the name.
    /// The module of a document has the span `(0, 0)`.
    Declaration(ProjectRelativePath, (u32, u32)),
    /// A symbol that the pack declares in [`NativeOutput::virtual_symbols`], by its key.
    Virtual(String),
}

/// A reference that a native pack found, with every target that it can name.
///
/// One target is a resolved reference. Two or more targets are an ambiguous reference.
/// No target is an unresolved reference.
#[derive(Clone, Debug)]
pub struct NativeReference {
    pub span: (u32, u32),
    pub role: ReferenceRole,
    pub targets: Vec<NativeTarget>,
    /// Why the pack found no target, as the stable code of the reason: `target-skipped` for a
    /// file that the pack skipped, such as a note over its size limit. The file has no
    /// declaration, so `targets` has no entry for it. When no target is left, the reference is
    /// unresolved with this reason, not `no-path`. `None`: the pack gives no reason.
    pub reason: Option<&'static str>,
    /// How the reference names its target in the source. `None`: the pack does not say.
    pub kind: Option<ReferenceKind>,
    /// The reference names a supertype in the header of a class.
    pub supertype: Option<NativeSupertype>,
    /// The object before the name has several types, and each target is the member of one of them.
    /// `false`: several targets compete, and the pack does not say which one is right.
    pub union: bool,
}

/// A supertype in the header of a class, for [`NativeReference::supertype`].
#[derive(Clone, Copy, Debug)]
pub struct NativeSupertype {
    /// The header entry gives type arguments, such as `Base[T]`.
    pub has_arguments: bool,
}

/// A document of a native pack.
#[derive(Clone, Debug)]
pub struct NativeDocument {
    pub path: ProjectRelativePath,
    /// A stub has no text of its own. It exists to define a symbol, for example for a file
    /// that is not source code. The core gives it empty text, no language, and a definition
    /// at the start, and it merges the stub into a document of another pack at the same path.
    pub stub: bool,
    /// The document has a module. The module has the empty span `(0, 0)`.
    pub module: bool,
    /// The facts that the identity store needs, for the document itself.
    pub outline: Option<OutlineRecord>,
    pub declarations: Vec<NativeDeclaration>,
    /// The extents of the nodes that hold declarations and have no name, such as a lambda, in
    /// bytes. The project model sees the declarations inside as inside an anonymous scope.
    pub scopes: Vec<(u32, u32)>,
    /// The extents of the nodes that hold the parts of a type and declare no type themselves,
    /// with a name for each, such as a block that adds methods to a type. The project model sees
    /// the declarations inside as inside a class of that name.
    pub named_scopes: Vec<((u32, u32), String)>,
    pub references: Vec<NativeReference>,
}

/// A link or an embed that a native pack found. It adds facts to the references of the pack:
/// the kind of link, its label, and the state of the link and of its anchor.
#[derive(Clone, Debug)]
pub struct NativeLink {
    /// The document that holds the link.
    pub path: ProjectRelativePath,
    /// The link embeds its target: it has the role [`ReferenceRole::Read`].
    pub embed: bool,
    /// The kind of link in the language of the pack, such as `wikilink`.
    pub kind: String,
    /// The span of the whole link.
    pub span: (u32, u32),
    /// The span of the reference that names the target. `None` when no reference names it: a
    /// link to its own note has the anchor reference only.
    pub reference_span: Option<(u32, u32)>,
    /// The span of the reference that names the anchor, when the anchor resolves and has a
    /// reference of its own.
    pub anchor_span: Option<(u32, u32)>,
    pub label: Option<String>,
    /// `resolved`, `missing`, `ambiguous`, or `skipped-target`.
    pub state: &'static str,
    /// `resolved`, `missing`, `unchecked`, or `none`.
    pub anchor_state: &'static str,
}

/// A symbol that no document of the project declares, such as a tag.
#[derive(Clone, Debug)]
pub struct VirtualSymbol {
    pub key: String,
    pub identity: ExternalIdentity,
}

/// What a native pack gives back.
#[derive(Debug, Default)]
pub struct NativeOutput {
    pub documents: Vec<NativeDocument>,
    /// The links and embeds of the documents. Each link has references in its document.
    pub links: Vec<NativeLink>,
    pub virtual_symbols: Vec<VirtualSymbol>,
    pub diagnostics: Vec<Diagnostic>,
    /// The input that the pack lost, such as a note over its size limit.
    /// [`NativeOutput::lose`] is the only way to add one: the loss and its diagnostic go together.
    losses: Vec<InputLoss>,
}

impl NativeOutput {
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

/// A pack that reads its own files and resolves its own references.
///
/// The pack sees the whole project at once, so a reference can name a file of any kind.
/// The core runs the shared stages after it: the join of targets to declarations, the policy
/// of the project model, the symbol identities, and the writer.
pub trait NativeAnalysis: Send + Sync {
    /// The package identity that a project without a manifest uses.
    fn default_package(&self) -> Package;
    /// The file name of the manifest that the project model reads, such as `pyproject.toml`.
    /// The core reads it in the project root and in each shard. The default is none.
    fn manifest_name(&self) -> Option<&'static str> {
        None
    }
    /// What the core does with a class that has no C3 method resolution order, as
    /// [`Analysis::hierarchy_failure`] says.
    fn hierarchy_failure(&self) -> HierarchyFailure {
        HierarchyFailure::Unordered
    }
    /// What the core does with two class declarations that have one symbol, as
    /// [`Analysis::redeclaration`] says.
    fn redeclaration(&self) -> Redeclaration {
        Redeclaration::Merge
    }
    /// The supertypes that the runtime leaves out of the base list, as
    /// [`Analysis::omitted_supertypes`] says.
    fn omitted_supertypes(&self, header: &[HeaderSupertype<'_>]) -> Vec<usize> {
        let _ = header;
        Vec::new()
    }
    /// Build the project model for one run, as [`Analysis::project_model`] does. `root` is the
    /// project root. `files` lists every file that the pack owns, also a file that the model
    /// shadows. `manifests` holds each manifest that [`NativeAnalysis::manifest_name`] names and
    /// the core found.
    fn project_model(
        &self,
        root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Box<dyn ProjectModel>;
    /// Report input that the pack cannot use, such as a manifest that does not parse, as
    /// [`Analysis::input_problems`] does. The default reports nothing.
    fn input_problems(
        &self,
        root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Vec<InputProblem> {
        let _ = (root, files, manifests);
        Vec::new()
    }
}

/// The text of the warning for a file that a pack repaired. See [`Analysis::repair_syntax`].
pub(crate) const REPAIRED_SYNTAX: &str = "the grammar rejects this file. The pack repaired the syntax that it does not know. A repair can blank text, and a name in blanked text gets no occurrence";

/// A resolved supertype in the header of a class, for [`Analysis::omitted_supertypes`].
#[derive(Clone, Copy, Debug)]
pub struct HeaderSupertype<'a> {
    /// The SCIP symbol of the supertype.
    pub symbol: &'a str,
    /// The header entry gives type arguments, such as `Base[T]`.
    pub has_arguments: bool,
}

/// What the core does with a class whose C3 order fails: an inconsistent hierarchy or a cycle.
///
/// Each pack sets the behavior with [`Analysis::hierarchy_failure`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HierarchyFailure {
    /// Report the inconsistent hierarchy and choose no order.
    Unordered,
    /// Use the depth-first, left-to-right order.
    DepthFirst,
}

/// What the core does with two class declarations that have one symbol, such as the two
/// branches of an `if` and an `else`.
///
/// Each pack sets the behavior with [`Analysis::redeclaration`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redeclaration {
    /// The declarations are one class. Their supertypes join in one list. TypeScript declaration
    /// merging works this way.
    Merge,
    /// Each declaration is its own class at run time, and the name has one of them. The core
    /// cannot tell which one. The order of the class comes from the header of its first
    /// declaration that names a supertype. The overrides still use the supertypes of all
    /// declarations. A supertype that is the class itself names the earlier declaration, and
    /// the core drops it. Python works this way.
    First,
}
