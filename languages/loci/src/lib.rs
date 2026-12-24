//! The Loci language pack: notes with wikilinks, Markdown links, tags, and front matter links.
//!
//! The pack follows `loci-core` exactly. The scanner is a port of the walk of loci-core, and the
//! resolver copies its order and its states. A tie is `ambiguous`, and nothing picks a winner.
//! The pack is native: it reads its files and resolves its references itself, and the core
//! writes the index.
//!
//! # Selection
//!
//! The pack takes part in a run only when the project root has `.loci/vault.toml`.
//! It owns the files that end in `.md`. A project without that file gives its `.md` files to
//! no pack, as before. The other packs keep their files in a mixed project. An entry at that
//! path that is not a file, such as a folder, is a broken vault: [`LanguagePack::prepare`]
//! fails, and the pack never turns itself off.
//! The pack reads `discovery.include`, `discovery.exclude`, `[resolution]`, `[extract]`,
//! `[diagnostics] id_anchors`, `[diagnostics] clip_url_properties`, `[[analyzer]]`, `[[root]]`, `roots_file`, and `[policy]`:
//! `note_max_bytes`, `ignore_file`, and `id_template`. `discovery.link_targets` is read and
//! never applied, as in loci-core.
//!
//! The policy fails closed, as in loci-core. A bad `[policy]` value, a bad root, or an ignore
//! list or roots file that cannot be read fails [`LanguagePack::prepare`] with a message that
//! starts with `vault-manifest-invalid`. The run fails before it reads or writes any output,
//! whatever files the project holds. A path that the ignore list or `discovery.exclude` hides is
//! hidden from every pack, so a Python file in a hidden folder gets no index either.
//!
//! # Roots
//!
//! A root is a folder outside the vault, such as a code repository. Its files have the vault
//! path `<root name>/<path in the root>`. The pack lists them as loci-core does: `git ls-files`
//! for a `git` root, a walk for a `walk` root, then the filters of the root. It hands them to the
//! core, which routes each file to a pack by name. A Python file in a root goes to the Python
//! pack, and a `.md` file to this pack. A claimed file is a document with no structure. Any other
//! file is a link target. A link in a root resolves root-first. The Python and TypeScript packs
//! see the virtual paths, so they read no manifest of a root.
//!
//! A run with [`RootMode::ProjectOnly`] (`scippy index --project-root-only`) ignores every root.
//! The pack does not parse `[[root]]` or `roots_file`, and it does not read the roots file.
//! It lists no file of a root and hashes no roots file. The discovery rules, the ignore list, and
//! the id templates of the vault still apply to the project root. A link that would reach a root
//! has the state `missing`, as in a vault with no root.
//!
//! A note that is not UTF-8 is skipped with the warning `invalid-utf8`. loci-core reads it
//! lossy.
//!
//! A note over `note_max_bytes` is skipped with the warning `file-too-large`. Its path still
//! takes part in name resolution. A link that reaches only that note has the state
//! `skipped-target`. loci-core drops the note, and the link is `missing`. The oracle shape of
//! [`Record::to_json`] maps the state back. An alias of the note stays unread, so a link by
//! alias alone stays `missing`.
//!
//! # Symbols
//!
//! The package is `loci <vault> .`. `<vault>` is the name of the project folder.
//! A descriptor path starts with the path of the note. Each folder and the file are a namespace.
//!
//! | Thing | Descriptor | Kind |
//! |---|---|---|
//! | note | `dir/Note.md/` | file |
//! | heading | `dir/Note.md/Heading text.` | namespace |
//! | block id | ``dir/Note.md/`^id`.`` | key |
//! | footnote | ``dir/Note.md/`fn:x`.`` | key |
//! | HTML id | ``dir/Note.md/`id:x`.`` | key |
//! | alias | ``dir/Note.md/`alias:Name`.`` | key |
//! | attachment | `dir/pic.png/` | file |
//! | tag | `a/b/` in the package `loci tags .` | key |
//!
//! A heading is keyed by its text. A footnote definition and an HTML id are anchors like a block id. The second heading with the same text is `text~2`, and so on.
//! A tag is keyed by its case-folded text, and `/` nests it.
//!
//! # Occurrences
//!
//! The definition of a note is the empty range at 0:0. The definition of a heading is the heading
//! line. The definition of a block id is the caret and the id. The definition of an alias is the
//! front matter item. An attachment is a stub document with a definition at 0:0.
//!
//! A link with no anchor, or with an anchor that does not resolve, is one reference over the
//! whole link. It names the note. A link with a resolved anchor has two references: one over the
//! target part names the note, and one over the anchor part names the heading, the block, or the
//! id. A link to its own note has no target part, so it has the anchor reference only.
//! An embed has the read-access role. A link that is `missing` or `ambiguous` has no occurrence.
//! A tag is a reference to a symbol of the tag package.

mod config;
pub mod facts;
mod front;
mod ident;
mod note;
mod policy;
mod resolve;
mod roots;
mod scan;
mod text;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use scippy_core::{
    DeclKind, Descriptor, Diagnostic, Engine, ExternalIdentity, ExtraFile, ExtraFiles, Identity,
    IdentityFamily, InputLimits, InputLoss, InputProblem, LanguagePack, LossReason, Manifest,
    NativeAnalysis, NativeDeclaration, NativeDocument, NativeInput, NativeLink, NativeOutput,
    NativeReference, NativeTarget, Package, PrepareError, PreparedPack, ProjectFile, ProjectModel,
    ProjectRelativePath, Reach, ReferenceRole, RootMode, Scope, Severity, Stage, SymbolKind,
    VirtualSymbol, WalkRules,
};

pub use config::{GlobSet, Settings};
pub use note::{Note, analyze_note};
pub use policy::{IdTemplate, IgnoreList};
pub use resolve::{Classified, Record, Resolution, State, Vault, classify};
pub use roots::{Listing, RootSpec};
pub use scan::{Anchor, AnchorKind, Kind, Relation, TagOccurrence, TagOrigin};

use resolve::Excluder;
use text::casefold;

/// The Loci language pack.
pub struct LociPack;

impl LanguagePack for LociPack {
    fn id(&self) -> &'static str {
        "loci"
    }

    fn identity_family(&self) -> IdentityFamily {
        IdentityFamily::Notes
    }

    fn scip_language(&self) -> &'static str {
        "Markdown"
    }

    fn accepts(&self, path: &Path) -> bool {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
    }

    fn engine(&self) -> Option<Engine<'_>> {
        Some(Engine::Native(self))
    }

    fn enabled(&self, root: &Path) -> bool {
        // A folder or a broken link at the path is not a vault, but it must refuse the run:
        // `prepare` says so. A silent skip would drop every note of the project.
        config::manifest_exists(root)
    }

    fn prepare(&self, root: &Path, mode: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        let fail = |message: String| PrepareError {
            pack: "loci",
            message,
        };
        // Parse the vault once. A fault refuses the vault, as in loci-core: it never means
        // "ignore nothing".
        match Settings::read_with(root, mode) {
            Ok(Some(settings)) => Ok(Box::new(Prepared {
                settings,
                listing: OnceLock::new(),
            })),
            Ok(None) => Err(fail("the folder has no .loci/vault.toml".to_string())),
            Err(message) => Err(fail(format!("vault-manifest-invalid: {message}"))),
        }
    }
}

/// The vault of one run: the settings that [`LociPack::prepare`] parsed, and the listing of
/// the extra roots. Discovery and analysis share both.
struct Prepared {
    settings: Settings,
    /// The listing of the extra roots. The first caller of [`Prepared::listing`] reads it.
    listing: OnceLock<Listing>,
}

impl Prepared {
    fn listing(&self) -> &Listing {
        self.listing.get_or_init(|| Listing::of(&self.settings))
    }
}

impl PreparedPack for Prepared {
    fn walk_rules(&self) -> WalkRules {
        // The walker ignores some folders by default. The vault decides for its own files.
        let excluder = Mutex::new(Excluder::new(&self.settings));
        let hide = Mutex::new(Excluder::new(&self.settings));
        let ignore = self.settings.ignore.clone();
        WalkRules {
            enter_ignored: Some(Box::new(move |dir| {
                !excluder.lock().expect("lock").folder(dir)
            })),
            // A path that the vault excludes or ignores is hidden from every pack.
            hidden: Some(Box::new(move |path| {
                hide.lock().expect("lock").file(path) || ignore.ignored(path)
            })),
        }
    }

    fn extra_files(&self) -> ExtraFiles {
        let settings = &self.settings;
        if settings.roots.is_empty() {
            return ExtraFiles::default();
        }
        let mut stages = scippy_core::StageLog::new();
        let mark = stages.start();
        let listing = self.listing();
        stages.add("listing", mark);
        stages.print("loci-extra-files");
        // Each root is a repository of its own. Only notes link across roots.
        let mut extra = ExtraFiles::with_shards(
            settings
                .roots
                .iter()
                .filter_map(|r| ProjectRelativePath::new(&r.name).ok())
                .collect(),
        );
        for (name, code) in &listing.diagnostics {
            let reason = if *code == "root_unavailable" {
                LossReason::RootUnavailable
            } else {
                LossReason::RootListFailed
            };
            // The files of the root are lost. A valid empty root has no diagnostic.
            extra.lose(InputProblem::new(
                Severity::Warning,
                Stage::Discover,
                reason,
                InputLoss::at_text(name, reason).scope,
                None,
                format!("the root {name} lists no files"),
            ));
        }
        // What a lister dropped inside a root: a folder that it cannot read, a name that it
        // cannot use, a file that it cannot read.
        for problem in &listing.problems {
            extra.lose(problem.clone());
        }
        // A note over every cap. The core never sees it, so the pack reports it. A note that
        // is smaller than the cap of the walker has its report in `analyze`.
        let walker_cap = vault_walker_cap(settings);
        for (path, size, cap) in listing.skipped.iter().filter(|(_, s, _)| *s > walker_cap) {
            extra.lose(InputProblem::at(
                Severity::Warning,
                Stage::Discover,
                LossReason::FileTooLarge,
                path,
                format!("skipped: {size} bytes exceed the limit of {cap} bytes"),
            ));
        }
        // A root inside another root is legal. Each file that both list stays in the inner root.
        for overlap in &listing.overlaps {
            extra.diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                stage: Stage::Discover,
                file: None,
                range: None,
                code: "root-overlap",
                message: format!(
                    "the root {} lies inside the root {}; a file that both list stays in {}",
                    overlap.inner, overlap.outer, overlap.inner
                ),
            });
        }
        extra.aliases = settings.aliases();
        for (path, size) in listing.sources.iter().chain(&listing.link_targets) {
            let (Ok(rel), Some(real)) = (
                ProjectRelativePath::new(path),
                Listing::real_path(settings, path),
            ) else {
                continue;
            };
            extra.files.push(ExtraFile {
                path: rel,
                real,
                size: *size,
            });
        }
        extra
    }

    /// The vault settings, the ignore list, and the roots file. All three change the facts.
    /// A project-root-only run leaves out the roots file: it does not read it.
    fn support_inputs(&self) -> Vec<PathBuf> {
        let mut files = vec![Path::new(".loci").join("vault.toml")];
        for name in [&self.settings.ignore_file, &self.settings.roots_file]
            .into_iter()
            .flatten()
        {
            // The pack expands `~` and a relative path as loci-core does.
            if let Ok(path) = policy::expand_user(name) {
                files.push(path);
            }
        }
        files
    }

    fn input_limits(&self) -> Option<InputLimits> {
        // A file of a vault is a note. The cap of the vault and of its roots is the limit of a file.
        Some(InputLimits {
            max_file_bytes: vault_walker_cap(&self.settings),
            max_total_bytes: VAULT_MAX_TOTAL_BYTES,
        })
    }

    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        let settings = &self.settings;
        let mut output = NativeOutput::default();
        let mut stages = scippy_core::StageLog::new();
        let in_root = |path: &str| {
            path.split_once('/')
                .is_some_and(|(head, _)| settings.roots.iter().any(|r| r.name == head))
        };
        let files: Vec<(String, u64)> = input
            .files
            .iter()
            .filter(|f| !in_root(f.path.as_str()))
            .map(|f: &ProjectFile| (f.path.as_str().to_string(), f.size))
            .collect();
        let mark = stages.start();
        let classified = classify(&files, settings, self.listing());
        stages.add("classify", mark);
        // The walker already warns about a file over the largest cap. Warn about the rest.
        let walker_cap = vault_walker_cap(settings);
        for (path, size, cap) in classified.skipped.iter() {
            if *size <= walker_cap {
                output.lose(InputProblem::at(
                    Severity::Warning,
                    Stage::Discover,
                    LossReason::FileTooLarge,
                    path,
                    format!("skipped: {size} bytes exceed the limit of {cap} bytes"),
                ));
            }
        }
        let wanted: HashSet<&str> = classified
            .sources
            .iter()
            .map(String::as_str)
            .filter(|p| is_note(p))
            .collect();
        let mark = stages.start();
        let mut notes: BTreeMap<String, Note> = BTreeMap::new();
        for source in input.sources {
            if wanted.contains(source.path.as_str()) {
                notes.insert(
                    source.path.as_str().to_string(),
                    analyze_note(source.text.as_bytes(), settings),
                );
            }
        }
        // A note that the core could not read is still a note, with no facts.
        for path in classified.sources.iter().filter(|p| is_note(p)) {
            notes.entry(path.clone()).or_default();
        }
        stages.add("analyze_notes", mark);
        let mark = stages.start();
        let vault = Vault::new(settings, &classified, &notes);
        stages.add("vault_new", mark);
        // `build_output` holds the stage `resolve`: the time of all calls to `Vault::records`.
        let mark = stages.start();
        build_output(input, &vault, &notes, &mut output, &mut stages);
        stages.add("build_output", mark);
        stages.print("loci-analyze");
        output
    }
}

/// The size limit of one file in the walker: the largest note cap of the vault and its roots.
fn vault_walker_cap(settings: &Settings) -> u64 {
    settings
        .roots
        .iter()
        .map(|r| r.note_max_bytes)
        .chain([settings.note_max_bytes])
        .max()
        .unwrap_or(settings.note_max_bytes)
}

/// The total input limit when a vault is active: 4 GiB. A vault has far more text than code.
const VAULT_MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const TAG_PACKAGE: &str = "tags";

/// The identity policy of the pack.
struct LociModel {
    package: Package,
}

fn path_descriptors(path: &ProjectRelativePath) -> Vec<Descriptor> {
    path.as_str()
        .split('/')
        .map(|s| Descriptor::Namespace(s.to_string()))
        .collect()
}

impl ProjectModel for LociModel {
    fn package(&self) -> Option<Package> {
        Some(self.package.clone())
    }

    fn resolver_globals(&self, _path: &ProjectRelativePath) -> Vec<(String, String)> {
        Vec::new()
    }

    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        let name = path.as_str().rsplit('/').next().unwrap_or(path.as_str());
        Some(Identity {
            reach: Reach::Global,
            descriptors: path_descriptors(path),
            kind: SymbolKind::File,
            display_name: name.to_string(),
        })
    }

    fn reads_siblings(&self) -> bool {
        false
    }

    fn identity(
        &self,
        path: &ProjectRelativePath,
        _scopes: &[Scope],
        declaration: &Scope,
        _siblings: &[Scope],
    ) -> Identity {
        let mut descriptors = path_descriptors(path);
        descriptors.push(Descriptor::Term(declaration.name.clone()));
        let kind = match declaration.kind {
            DeclKind::Section => SymbolKind::Namespace,
            _ => SymbolKind::Key,
        };
        Identity {
            reach: Reach::Global,
            descriptors,
            kind,
            display_name: declaration.name.clone(),
        }
    }
}

impl NativeAnalysis for LociPack {
    fn default_package(&self) -> Package {
        Package {
            manager: "loci".to_string(),
            name: "vault".to_string(),
            version: String::new(),
        }
    }

    fn project_model(
        &self,
        root: &Path,
        _: &[ProjectRelativePath],
        _: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        let name = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("vault")
            .to_string();
        Box::new(LociModel {
            package: Package {
                manager: "loci".to_string(),
                name,
                version: String::new(),
            },
        })
    }
}

/// A note is a Markdown file. Another source is a claimed file, a document with no structure.
fn is_note(path: &str) -> bool {
    path.to_lowercase().ends_with(".md")
}

fn span(range: (usize, usize)) -> (u32, u32) {
    (range.0 as u32, range.1 as u32)
}

/// A kind of symbol name in one note. Each kind has its own occurrence counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Namespace {
    Heading,
    Block,
    Footnote,
    Element,
    Alias,
}

impl Namespace {
    const ALL: [Namespace; 5] = [
        Namespace::Heading,
        Namespace::Block,
        Namespace::Footnote,
        Namespace::Element,
        Namespace::Alias,
    ];

    /// The reserved prefix of the namespace. A heading has none.
    fn prefix(self) -> &'static str {
        match self {
            Namespace::Heading => "",
            Namespace::Block => "^",
            Namespace::Footnote => "fn:",
            Namespace::Element => "id:",
            Namespace::Alias => "alias:",
        }
    }
}

/// The symbol name of literal text. It is injective in (namespace, text, occurrence).
///
/// - Each literal `~` becomes `~~`.
/// - The second use of a name in the namespace appends `~` and the decimal occurrence.
/// - A heading text that begins with the prefix of another namespace gets a leading `~`.
///   Heading text that begins with `~` is escaped by the first rule already, so `~` followed
///   by a character other than `~` and a digit marks this escape.
fn symbol_name(namespace: Namespace, text: &str, occurrence: u32) -> String {
    let escaped = text.replace('~', "~~");
    let mut name = String::with_capacity(escaped.len() + 8);
    if namespace == Namespace::Heading
        && Namespace::ALL
            .iter()
            .any(|n| !n.prefix().is_empty() && escaped.starts_with(n.prefix()))
    {
        name.push('~');
    }
    name.push_str(namespace.prefix());
    name.push_str(&escaped);
    if occurrence > 1 {
        name.push('~');
        name.push_str(&occurrence.to_string());
    }
    name
}

/// The occurrence counters of one note, one set for each namespace.
#[derive(Default)]
struct SymbolNames {
    seen: HashMap<(Namespace, String), u32>,
}

impl SymbolNames {
    /// The name of the next use of the text in the namespace.
    fn unique(&mut self, namespace: Namespace, text: &str) -> String {
        let count = self.seen.entry((namespace, text.to_string())).or_insert(0);
        *count += 1;
        symbol_name(namespace, text, *count)
    }
}

fn build_output(
    input: &NativeInput,
    vault: &Vault,
    notes: &BTreeMap<String, Note>,
    output: &mut NativeOutput,
    stages: &mut scippy_core::StageLog,
) {
    let readable: HashSet<&str> = input.sources.iter().map(|s| s.path.as_str()).collect();
    let texts: HashMap<&str, &str> = input
        .sources
        .iter()
        .map(|s| (s.path.as_str(), &*s.text))
        .collect();
    let mut tag_keys: HashSet<String> = HashSet::new();
    let mut stubs: BTreeMap<String, ProjectRelativePath> = BTreeMap::new();
    for (path, note) in notes {
        if !readable.contains(path.as_str()) {
            continue;
        }
        let Ok(rel) = ProjectRelativePath::new(path) else {
            continue;
        };
        let mut declarations = Vec::new();
        let records = ident::anchor_records(note, texts.get(path.as_str()).copied().unwrap_or(""));
        let sections = ident::section_ranges(note);
        let mut names = SymbolNames::default();
        let mut spans: HashSet<(usize, usize)> = HashSet::new();
        for anchor in &note.anchors {
            // One tag can give two ids. One span has one declaration.
            if !spans.insert(anchor.span) {
                continue;
            }
            let (kind, name) = match anchor.kind {
                AnchorKind::Heading => (
                    DeclKind::Section,
                    names.unique(Namespace::Heading, &anchor.text),
                ),
                AnchorKind::Block => (
                    DeclKind::Anchor,
                    names.unique(Namespace::Block, &anchor.text),
                ),
                AnchorKind::Footnote => (
                    DeclKind::Anchor,
                    names.unique(Namespace::Footnote, &anchor.text),
                ),
                AnchorKind::Html => (
                    DeclKind::Anchor,
                    names.unique(Namespace::Element, &anchor.text),
                ),
            };
            declarations.push(NativeDeclaration {
                span: span(anchor.span),
                name,
                kind,
                of_module: false,
                whole: None,
                digests: None,
                outline: records.get(&anchor.span).cloned(),
                extent: sections
                    .get(&anchor.span)
                    .filter(|_| kind == DeclKind::Section)
                    .map(|r| span(r.extent)),
                body: sections
                    .get(&anchor.span)
                    .filter(|_| kind == DeclKind::Section)
                    .map(|r| span(r.body)),
            });
        }
        for (alias, start, end) in &note.aliases {
            if alias.is_empty() || start >= end {
                continue;
            }
            declarations.push(NativeDeclaration {
                span: span((*start, *end)),
                name: names.unique(Namespace::Alias, alias),
                kind: DeclKind::Alias,
                of_module: true,
                whole: None,
                digests: None,
                outline: None,
                extent: None,
                body: None,
            });
        }
        let mut references = Vec::new();
        let mark = stages.start();
        let records = vault.records(path, note);
        stages.add("resolve", mark);
        for record in records {
            if record.kind == Kind::Tag {
                let key = casefold(&record.target);
                if key.is_empty() || key.split('/').any(str::is_empty) {
                    continue;
                }
                if tag_keys.insert(key.clone()) {
                    output.virtual_symbols.push(VirtualSymbol {
                        key: key.clone(),
                        identity: ExternalIdentity {
                            package: Package {
                                manager: "loci".to_string(),
                                name: TAG_PACKAGE.to_string(),
                                version: String::new(),
                            },
                            descriptors: key
                                .split('/')
                                .map(|s| Descriptor::Namespace(s.to_string()))
                                .collect(),
                            kind: SymbolKind::Key,
                            display_name: key.clone(),
                        },
                    });
                }
                references.push(NativeReference {
                    span: span(record.span),
                    role: ReferenceRole::Reference,
                    targets: vec![NativeTarget::Virtual(key)],
                    reason: None,
                    kind: None,
                    supertype: None,
                });
                continue;
            }
            // The facts of the link that the references do not carry. The reference spans change
            // below, when the anchor has a reference of its own.
            let mut link = NativeLink {
                path: rel.clone(),
                embed: record.embed,
                kind: record.kind.name().to_string(),
                span: span(record.span),
                reference_span: Some(span(record.span)),
                anchor_span: None,
                label: record.label.clone(),
                state: record.state.name(),
                anchor_state: record.anchor_state,
            };
            let module = |p: &str| {
                ProjectRelativePath::new(p)
                    .ok()
                    .map(|p| NativeTarget::Declaration(p, (0, 0)))
            };
            let targets: Vec<NativeTarget> = match (record.state, &record.target_path) {
                (State::Resolved, Some(target)) => {
                    let anchor = (record.anchor_state == "resolved")
                        .then_some(record.anchor_span)
                        .flatten();
                    // A target that is not a note is an attachment or a claimed file: it gets a stub.
                    if !notes.contains_key(target)
                        && let Ok(p) = ProjectRelativePath::new(target)
                    {
                        stubs.entry(target.clone()).or_insert(p);
                    }
                    let role = if record.embed {
                        ReferenceRole::Read
                    } else {
                        ReferenceRole::Reference
                    };
                    // A resolved anchor gives two references: the note and the anchor.
                    if let (Some(a), Some((target_part, anchor_part)), Ok(p)) =
                        (anchor, record.parts, ProjectRelativePath::new(target))
                    {
                        link.reference_span = None;
                        if target_part.0 < target_part.1 {
                            link.reference_span = Some(span(target_part));
                            references.push(NativeReference {
                                span: span(target_part),
                                role,
                                targets: module(target).into_iter().collect(),
                                reason: None,
                                kind: None,
                                supertype: None,
                            });
                        }
                        link.anchor_span = Some(span(anchor_part));
                        references.push(NativeReference {
                            span: span(anchor_part),
                            role,
                            targets: vec![NativeTarget::Declaration(p, span(a))],
                            reason: None,
                            kind: None,
                            supertype: None,
                        });
                        output.links.push(link);
                        continue;
                    }
                    match (anchor, ProjectRelativePath::new(target)) {
                        (Some(a), Ok(p)) => vec![NativeTarget::Declaration(p, span(a))],
                        _ => module(target).into_iter().collect(),
                    }
                }
                (State::Ambiguous, _) => {
                    // Every candidate needs a declaration, or a tie would look like one target.
                    // A candidate that is not a note is an attachment: it gets a stub.
                    // A skipped note has no declaration and gets no stub.
                    let indexed: Vec<&String> = record
                        .candidates
                        .iter()
                        .filter(|c| !vault.is_skipped(c))
                        .collect();
                    for c in &indexed {
                        if !notes.contains_key(*c)
                            && let Ok(p) = ProjectRelativePath::new(c)
                        {
                            stubs.entry((*c).clone()).or_insert(p);
                        }
                    }
                    // One indexed candidate would look like a resolved link, so a tie with a
                    // skipped note keeps its targets only when two indexed candidates remain.
                    if indexed.len() < record.candidates.len() && indexed.len() < 2 {
                        Vec::new()
                    } else {
                        indexed.iter().filter_map(|c| module(c)).collect()
                    }
                }
                _ => Vec::new(),
            };
            // The link reaches a skipped note, and no target names it.
            let target_skipped = targets.is_empty()
                && match record.state {
                    State::SkippedTarget => true,
                    State::Ambiguous => record.candidates.iter().any(|c| vault.is_skipped(c)),
                    _ => false,
                };
            references.push(NativeReference {
                reason: target_skipped.then_some("target-skipped"),
                kind: None,
                supertype: None,
                span: span(record.span),
                role: if record.embed {
                    ReferenceRole::Read
                } else {
                    ReferenceRole::Reference
                },
                targets,
            });
            output.links.push(link);
        }
        output.documents.push(NativeDocument {
            path: rel,
            stub: false,
            module: true,
            outline: Some(ident::note_record(note)),
            declarations,
            scopes: Vec::new(),
            references,
        });
    }
    for (_, path) in stubs {
        output.documents.push(NativeDocument {
            path,
            stub: true,
            module: true,
            outline: None,
            declarations: Vec::new(),
            scopes: Vec::new(),
            references: Vec::new(),
        });
    }
}

impl Record {
    /// The record in the shape of `graph/relations` of loci-core (USER.md section 28).
    ///
    /// This is the oracle comparison. loci-core has no state for a note over its size limit.
    /// It drops the note, so a link to it is `missing`. Scippy gives `skipped-target`, and the
    /// anchor state `unchecked` when the link has an anchor. This shape maps both back to the
    /// loci-core form: state `missing`, anchor state `none`, and no target. The mapping covers
    /// a link that reaches only a skipped note. A tie that includes a skipped note keeps the
    /// state `ambiguous` and all candidates. loci-core would not see the skipped candidate.
    pub fn to_json(&self) -> serde_json::Value {
        let skipped = self.state == State::SkippedTarget;
        let state = if skipped { State::Missing } else { self.state };
        let (anchor_state, anchor_kind, anchor_span) = if skipped {
            ("none", None, None)
        } else {
            (self.anchor_state, self.anchor_kind, self.anchor_span)
        };
        serde_json::json!({
            "source": self.source,
            "kind": self.kind.name(),
            "embed": self.embed,
            "span": [self.span.0, self.span.1],
            "target": self.target,
            "label": self.label,
            "heading": self.heading,
            "block": self.block,
            "property": self.property,
            "origin": self.origin,
            "state": state.name(),
            "target_path": if skipped { None } else { self.target_path.as_ref() },
            "target_is_document": self.target_is_document,
            "candidates": self.candidates,
            "anchor_state": anchor_state,
            "anchor_kind": anchor_kind,
            "anchor_span": anchor_span.map(|s| [s.0, s.1]),
        })
    }
}

/// Every regular file below `root` with its size, sorted by path. It follows no link.
pub fn list_files(root: &Path) -> Vec<(String, u64)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, u64)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                walk(root, &path, out);
            } else if kind.is_file()
                && let (Ok(relative), Ok(meta)) = (path.strip_prefix(root), entry.metadata())
                && let Some(rel) = relative.to_str()
            {
                out.push((rel.replace('\\', "/"), meta.len()));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    files
}

/// The relations of a vault, with the resolution of loci-core. It serves the oracle tests.
///
/// `files` lists every file of the vault root with its size, and `extra` lists the files of the
/// extra roots. `read` gives the bytes of a note, by its vault path.
pub fn export_relations(
    settings: &Settings,
    files: &[(String, u64)],
    extra: &Listing,
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Vec<Record> {
    let classified = classify(files, settings, extra);
    let mut notes = BTreeMap::new();
    for path in classified.sources.iter().filter(|p| is_note(p)) {
        let note = read(path).map_or_else(Note::default, |raw| analyze_note(&raw, settings));
        notes.insert(path.clone(), note);
    }
    let vault = Vault::new(settings, &classified, &notes);
    notes
        .iter()
        .flat_map(|(path, note)| vault.records(path, note))
        .collect()
}

/// The relations of the vault at `root`, with its roots. It serves the oracle tests and the
/// example. It reads each note from its place on disk and writes nothing.
pub fn export_workspace(root: &Path) -> Result<Vec<Record>, String> {
    let settings = Settings::read(root)?.ok_or("the folder has no .loci/vault.toml")?;
    let files = list_files(root);
    let extra = Listing::of(&settings);
    Ok(export_relations(&settings, &files, &extra, |path| {
        let real = Listing::real_path(&settings, path).unwrap_or_else(|| root.join(path));
        std::fs::read(real).ok()
    }))
}

#[cfg(test)]
mod name_tests {
    use super::*;

    /// The inverse of `symbol_name`.
    fn decode(name: &str) -> (Namespace, String, u32) {
        let mut rest = name;
        let mut namespace = Namespace::Heading;
        let mut text = String::new();
        let mut escaped_prefix = false;
        let mut chars = rest.chars();
        if chars.next() == Some('~')
            && chars
                .next()
                .is_some_and(|c| c != '~' && !c.is_ascii_digit())
        {
            escaped_prefix = true;
            rest = &rest[1..];
        }
        if !escaped_prefix {
            for n in Namespace::ALL {
                if !n.prefix().is_empty() && rest.starts_with(n.prefix()) {
                    namespace = n;
                    rest = &rest[n.prefix().len()..];
                    break;
                }
            }
        }
        let mut occurrence = 1;
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c != '~' {
                text.push(c);
            } else if rest[i + 1..].starts_with('~') {
                text.push('~');
                chars.next();
            } else {
                occurrence = rest[i + 1..].parse().unwrap();
                break;
            }
        }
        (namespace, text, occurrence)
    }

    #[test]
    fn plain_names_do_not_change() {
        assert_eq!(symbol_name(Namespace::Heading, "Top", 1), "Top");
        assert_eq!(symbol_name(Namespace::Heading, "Top", 2), "Top~2");
        assert_eq!(symbol_name(Namespace::Block, "x", 1), "^x");
        assert_eq!(symbol_name(Namespace::Footnote, "1", 3), "fn:1~3");
        assert_eq!(symbol_name(Namespace::Element, "a", 1), "id:a");
        assert_eq!(symbol_name(Namespace::Alias, "b", 2), "alias:b~2");
        assert_eq!(symbol_name(Namespace::Heading, "a/b é #", 1), "a/b é #");
    }

    #[test]
    fn a_literal_suffix_differs_from_an_occurrence() {
        let mut names = SymbolNames::default();
        let all: Vec<String> = ["A", "A", "A~2"]
            .iter()
            .map(|t| names.unique(Namespace::Heading, t))
            .collect();
        assert_eq!(all, ["A", "A~2", "A~~2"]);
    }

    #[test]
    fn a_heading_with_a_reserved_prefix_differs_from_the_other_namespace() {
        let mut names = SymbolNames::default();
        assert_eq!(names.unique(Namespace::Block, "x"), "^x");
        assert_eq!(names.unique(Namespace::Heading, "^x"), "~^x");
        assert_eq!(names.unique(Namespace::Footnote, "y"), "fn:y");
        assert_eq!(names.unique(Namespace::Heading, "fn:y"), "~fn:y");
        // The counters are separate: the second heading `^x` is not the second block `^x`.
        assert_eq!(names.unique(Namespace::Heading, "^x"), "~^x~2");
        assert_eq!(names.unique(Namespace::Block, "x"), "^x~2");
    }

    #[test]
    fn special_text_round_trips() {
        for text in [
            "~",
            "~~",
            "~2",
            "^",
            "#",
            "/",
            "é",
            "日本語",
            "^x",
            "fn:",
            "id:a",
            "alias:z",
            "a~",
            "~a",
            "",
            "2",
            "~^x",
            "A~2",
            "😀~~3",
        ] {
            for namespace in Namespace::ALL {
                for occurrence in [1, 2, 10] {
                    let name = symbol_name(namespace, text, occurrence);
                    assert_eq!(
                        decode(&name),
                        (namespace, text.to_string(), occurrence),
                        "{name}"
                    );
                }
            }
        }
    }

    /// Different (namespace, text, occurrence) values give different names. The test builds every
    /// text of up to four characters from an alphabet of the special characters.
    #[test]
    fn different_values_give_different_names() {
        let alphabet = ['~', '^', '2', 'a', ':', 'f', 'n', '/', '#', 'é'];
        let mut texts = vec![String::new()];
        let mut layer = vec![String::new()];
        for _ in 0..4 {
            let mut next = Vec::new();
            for t in &layer {
                for c in alphabet {
                    next.push(format!("{t}{c}"));
                }
            }
            texts.extend(next.iter().cloned());
            layer = next;
        }
        let mut seen: HashMap<String, (Namespace, String, u32)> = HashMap::new();
        for text in &texts {
            for namespace in Namespace::ALL {
                for occurrence in 1..=3 {
                    let name = symbol_name(namespace, text, occurrence);
                    let value = (namespace, text.clone(), occurrence);
                    if let Some(old) = seen.insert(name.clone(), value.clone()) {
                        panic!("{name}: {old:?} and {value:?}");
                    }
                }
            }
        }
    }
}
