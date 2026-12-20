//! The emitter: turn documents, occurrences, and symbol facts into SCIP bytes.
//!
//! The model below is the input of the emitter. A later binding stage fills it.
//! The emitter checks the model, sorts it, and writes it in a fixed order.
//! The same facts in any order give the same bytes.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use protobuf::Message;
use scip::types::{
    Document as ScipDocument, Index, Metadata, MultiLineRange, Occurrence as ScipOccurrence,
    PositionEncoding, ProtocolVersion, Relationship, SingleLineRange, SymbolInformation,
    SymbolRole, TextEncoding, ToolInfo, occurrence::Typed_range, symbol_information::Kind,
};

use crate::error::ScippyError;
use crate::identity::SymbolId;
use crate::positions::{LineIndex, Range};
use crate::project::ProjectRelativePath;
use crate::result::AnalysisResult;

/// Why an occurrence exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Role {
    Reference,
    Definition,
    Import,
    /// The occurrence reads the content of the symbol, as an embed does.
    ReadAccess,
}

impl Role {
    /// The stable text of the role, as the analysis result keeps it.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Definition => "definition",
            Self::Import => "import",
            Self::ReadAccess => "read",
        }
    }

    /// The role with this text, or `None` for an unknown text.
    pub(crate) fn from_code(code: &str) -> Option<Self> {
        match code {
            "reference" => Some(Self::Reference),
            "definition" => Some(Self::Definition),
            "import" => Some(Self::Import),
            "read" => Some(Self::ReadAccess),
            _ => None,
        }
    }
}

/// A symbol occurrence. The span is in bytes of the document source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Occurrence {
    pub start_byte: u32,
    pub end_byte: u32,
    pub symbol: SymbolId,
    pub role: Role,
}

/// The kind of a symbol. Use `Unspecified` when the language pack does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Unspecified,
    Module,
    Class,
    Function,
    Method,
    Variable,
    Constant,
    Field,
    Parameter,
    Interface,
    Enum,
    EnumMember,
    TypeAlias,
    Namespace,
    TypeParameter,
    Property,
    File,
    Key,
}

impl SymbolKind {
    /// Every kind, in declaration order.
    const ALL: [SymbolKind; 18] = [
        Self::Unspecified,
        Self::Module,
        Self::Class,
        Self::Function,
        Self::Method,
        Self::Variable,
        Self::Constant,
        Self::Field,
        Self::Parameter,
        Self::Interface,
        Self::Enum,
        Self::EnumMember,
        Self::TypeAlias,
        Self::Namespace,
        Self::TypeParameter,
        Self::Property,
        Self::File,
        Self::Key,
    ];

    /// The stable name of the kind. It is the name of the variant.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Unspecified => "Unspecified",
            Self::Module => "Module",
            Self::Class => "Class",
            Self::Function => "Function",
            Self::Method => "Method",
            Self::Variable => "Variable",
            Self::Constant => "Constant",
            Self::Field => "Field",
            Self::Parameter => "Parameter",
            Self::Interface => "Interface",
            Self::Enum => "Enum",
            Self::EnumMember => "EnumMember",
            Self::TypeAlias => "TypeAlias",
            Self::Namespace => "Namespace",
            Self::TypeParameter => "TypeParameter",
            Self::Property => "Property",
            Self::File => "File",
            Self::Key => "Key",
        }
    }

    /// The kind with this name, or `None` for an unknown name.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Metadata of a symbol that the document defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SymbolInfo {
    pub symbol: SymbolId,
    pub kind: SymbolKind,
    pub display_name: String,
    /// The symbols that this symbol implements, sorted. An override method implements the
    /// method of the base class that it shadows.
    pub implements: Vec<SymbolId>,
    /// The symbols that this symbol refers to, sorted. An alias refers to its document.
    pub references: Vec<SymbolId>,
    /// The identity facts. The SCIP output ignores them.
    pub decl: Option<crate::snapshot::DeclRecord>,
}

/// One source file.
#[derive(Clone, Debug)]
pub(crate) struct Document {
    pub path: ProjectRelativePath,
    /// The SCIP language name, for example `Python`.
    pub language: String,
    /// The text that the occurrence spans refer to. It is not written to the index.
    /// It may stay empty when the document has no occurrences.
    pub source: std::sync::Arc<str>,
    pub occurrences: Vec<Occurrence>,
    pub symbols: Vec<SymbolInfo>,
    /// The definition sites of the global symbols. The SCIP output ignores them.
    pub sites: Vec<crate::snapshot::AnalysisSite>,
}

/// What the encoder reads. [`AnalysisResult::encode_scip`] builds it from the result, and it
/// lives only for one call of the encoder.
#[derive(Clone, Debug)]
pub(crate) struct ScipInput {
    /// The absolute project root. The emitter writes it as a `file://` URI.
    pub project_root: PathBuf,
    pub documents: Vec<Document>,
    /// Symbols that documents reference and that no document of the project defines.
    pub external_symbols: Vec<SymbolInfo>,
}

/// Check, sort, and serialize the index.
pub(crate) fn encode(index: ScipInput) -> Result<Vec<u8>, ScippyError> {
    build(index)?
        .write_to_bytes()
        .map_err(|e| ScippyError::Serialize(e.to_string()))
}

/// Encode the SCIP index of an analysis result.
pub(crate) fn encode_result(result: &AnalysisResult) -> Result<Vec<u8>, ScippyError> {
    encode(result.scip_input()?)
}

/// Write SCIP bytes to `output` through a temporary file and a rename.
/// A failure leaves no truncated file at `output`.
pub fn write_scip(output: &Path, bytes: &[u8]) -> Result<(), ScippyError> {
    write_atomic(output, bytes)
}

/// How many temporary names `write_atomic` tries before it gives up.
const TEMP_ATTEMPTS: u32 = 64;

/// Count the temporary names of this process, so that two writes never pick one name.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The name of a temporary file: `.scippy-tmp-<process id>-<count>`.
///
/// The name holds no part of the output name, so its length does not depend on the output name.
/// An output name of 255 bytes, the limit of most file systems, still works.
fn temp_name(count: u64) -> String {
    format!(".scippy-tmp-{}-{count}", std::process::id())
}

/// Write `bytes` to `path` through a temporary file in the same folder and a rename.
///
/// The write goes to the temporary file first. The rename then puts the complete file at `path`,
/// and the call syncs the folder, so the rename survives a crash. A failure leaves no truncated
/// file at `path`. An error names the temporary file when the failure belongs to it.
///
/// A kill between the creation of the temporary file and the rename leaves that file in the
/// folder. The run does not clean it up. Process ids are not reused soon, so a later run never
/// picks the same name. Delete a file named `.scippy-tmp-*` by hand when no `scippy` process
/// runs in that folder.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ScippyError> {
    write_atomic_with(path, bytes, || TEMP_COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn write_atomic_with(
    path: &Path,
    bytes: &[u8],
    next_count: impl FnMut() -> u64,
) -> Result<(), ScippyError> {
    if path.file_name().is_none() {
        return Err(ScippyError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::other("output path has no file name"),
        });
    }
    // `create_new` makes the file this call owns. Only an owned file gets removed.
    let (file, temp) = create_temp(path, next_count)?;
    let on_temp = |source| ScippyError::Io {
        path: temp.clone(),
        source,
    };
    let written = write_temp(file, bytes)
        .map_err(on_temp)
        .and_then(|()| {
            fs::rename(&temp, path).map_err(|e| {
                // The rename can fail because of the target. Name both paths.
                on_temp(std::io::Error::new(
                    e.kind(),
                    format!("cannot rename it to {}: {e}", path.display()),
                ))
            })
        });
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_parent(path)
}

/// Write, flush, and sync a new temporary file, and close it.
fn write_temp(mut file: fs::File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)?;
    file.flush()?;
    file.sync_all()
}

/// Sync the folder of `path`, so that a rename in it survives a crash.
fn sync_parent(path: &Path) -> Result<(), ScippyError> {
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    sync_folder(folder).map_err(|source| ScippyError::Io {
        path: folder.to_path_buf(),
        source,
    })
}

#[cfg(unix)]
fn sync_folder(folder: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;
    match fs::File::open(folder).and_then(|handle| handle.sync_all()) {
        // Some file systems cannot sync a folder. The rename is done, so go on.
        Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => Ok(()),
        other => other,
    }
}

/// Other systems have no portable way to sync a folder.
#[cfg(not(unix))]
fn sync_folder(_folder: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Create a new temporary file next to `path`. Never open an existing file. An error names the
/// temporary path that failed.
fn create_temp(
    path: &Path,
    mut next_count: impl FnMut() -> u64,
) -> Result<(fs::File, PathBuf), ScippyError> {
    let mut last = path.to_path_buf();
    for _ in 0..TEMP_ATTEMPTS {
        let temp = path.with_file_name(temp_name(next_count()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => return Ok((file, temp)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = temp,
            Err(source) => return Err(ScippyError::Io { path: temp, source }),
        }
    }
    Err(ScippyError::Io {
        path: last,
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free temporary file name",
        ),
    })
}

fn build(mut index: ScipInput) -> Result<Index, ScippyError> {
    index.documents.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(pair) = index.documents.windows(2).find(|w| w[0].path == w[1].path) {
        return Err(ScippyError::DuplicateDocument {
            path: pair[0].path.as_str().to_string(),
        });
    }

    let mut check = Collisions::default();
    let documents = index
        .documents
        .into_iter()
        .map(|document| build_document(document, &mut check))
        .collect::<Result<Vec<_>, _>>()?;

    let mut external: BTreeMap<SymbolId, SymbolInfo> = BTreeMap::new();
    for info in index.external_symbols {
        match external.get(&info.symbol) {
            Some(first) if *first != info => {
                return Err(collision(
                    &info.symbol,
                    "two different external symbol records".to_string(),
                ));
            }
            Some(_) => {}
            None => {
                external.insert(info.symbol.clone(), info);
            }
        }
    }

    Ok(Index {
        metadata: Some(Metadata {
            version: ProtocolVersion::UnspecifiedProtocolVersion.into(),
            tool_info: Some(ToolInfo {
                name: "scippy".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                ..Default::default()
            })
            .into(),
            project_root: root_uri(&index.project_root)?,
            text_document_encoding: TextEncoding::UTF8.into(),
            ..Default::default()
        })
        .into(),
        documents,
        external_symbols: external.into_values().map(scip_symbol).collect(),
        ..Default::default()
    })
}

/// Facts that must hold across documents.
#[derive(Default)]
struct Collisions {
    /// Which document defines each global symbol.
    definitions: BTreeMap<SymbolId, String>,
    /// Which document holds the symbol information of each global symbol.
    infos: BTreeMap<SymbolId, String>,
}

fn collision(symbol: &SymbolId, detail: String) -> ScippyError {
    ScippyError::SymbolCollision {
        symbol: symbol.as_str().to_string(),
        detail,
    }
}

fn build_document(document: Document, check: &mut Collisions) -> Result<ScipDocument, ScippyError> {
    let path = document.path.as_str();
    let lines = LineIndex::new(&document.source);
    if document.source.len() > i32::MAX as usize {
        return Err(ScippyError::InvalidRange {
            path: path.to_string(),
            start_byte: 0,
            end_byte: 0,
            reason: "source text is larger than 2 GiB",
        });
    }

    let mut occurrences = Vec::with_capacity(document.occurrences.len());
    for o in document.occurrences {
        // A definition may have an empty span, such as the module of a document.
        let range = if o.role == Role::Definition && o.start_byte == o.end_byte {
            lines.point(o.start_byte)
        } else {
            lines.range(o.start_byte, o.end_byte)
        }
        .map_err(|reason| ScippyError::InvalidRange {
            path: path.to_string(),
            start_byte: o.start_byte,
            end_byte: o.end_byte,
            reason,
        })?;
        occurrences.push((range, o.symbol, o.role));
    }
    occurrences.sort();
    occurrences.dedup();

    // A document may define one symbol at several sites, for example a rebound variable.
    // Two documents may not define one global symbol.
    // A local symbol belongs to its document, so two documents may use the same local id.
    for (_, symbol, role) in &occurrences {
        if *role == Role::Definition && !symbol.is_local() {
            let first = check
                .definitions
                .entry(symbol.clone())
                .or_insert_with(|| path.to_string());
            if first != path {
                return Err(collision(
                    symbol,
                    format!("defined in {first} and in {path}"),
                ));
            }
        }
    }

    let mut symbols: BTreeMap<SymbolId, SymbolInfo> = BTreeMap::new();
    for info in document.symbols {
        match symbols.get(&info.symbol) {
            Some(first) if *first != info => {
                return Err(collision(
                    &info.symbol,
                    format!("two different symbol records in {path}"),
                ));
            }
            Some(_) => {}
            None => {
                if !info.symbol.is_local() {
                    let first = check
                        .infos
                        .entry(info.symbol.clone())
                        .or_insert_with(|| path.to_string());
                    if first != path {
                        return Err(collision(
                            &info.symbol,
                            format!("symbol record in {first} and in {path}"),
                        ));
                    }
                }
                symbols.insert(info.symbol.clone(), info);
            }
        }
    }

    Ok(ScipDocument {
        language: document.language,
        relative_path: path.to_string(),
        occurrences: occurrences
            .into_iter()
            .map(|(range, symbol, role)| scip_occurrence(range, symbol, role))
            .collect(),
        symbols: symbols.into_values().map(scip_symbol).collect(),
        position_encoding: PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into(),
        ..Default::default()
    })
}

fn scip_occurrence(range: Range, symbol: SymbolId, role: Role) -> ScipOccurrence {
    let typed = if range.start_line == range.end_line {
        Typed_range::SingleLineRange(SingleLineRange {
            line: range.start_line as i32,
            start_character: range.start_character as i32,
            end_character: range.end_character as i32,
            ..Default::default()
        })
    } else {
        Typed_range::MultiLineRange(MultiLineRange {
            start_line: range.start_line as i32,
            start_character: range.start_character as i32,
            end_line: range.end_line as i32,
            end_character: range.end_character as i32,
            ..Default::default()
        })
    };
    let roles = match role {
        Role::Reference => 0,
        Role::Definition => SymbolRole::Definition as i32,
        Role::Import => SymbolRole::Import as i32,
        Role::ReadAccess => SymbolRole::ReadAccess as i32,
    };
    ScipOccurrence {
        symbol: symbol.as_str().to_string(),
        symbol_roles: roles,
        typed_range: Some(typed),
        ..Default::default()
    }
}

fn scip_symbol(info: SymbolInfo) -> SymbolInformation {
    let kind = match info.kind {
        SymbolKind::Unspecified => Kind::UnspecifiedKind,
        SymbolKind::Module => Kind::Module,
        SymbolKind::Class => Kind::Class,
        SymbolKind::Function => Kind::Function,
        SymbolKind::Method => Kind::Method,
        SymbolKind::Variable => Kind::Variable,
        SymbolKind::Constant => Kind::Constant,
        SymbolKind::Field => Kind::Field,
        SymbolKind::Parameter => Kind::Parameter,
        SymbolKind::Interface => Kind::Interface,
        SymbolKind::Enum => Kind::Enum,
        SymbolKind::EnumMember => Kind::EnumMember,
        SymbolKind::TypeAlias => Kind::TypeAlias,
        SymbolKind::Namespace => Kind::Namespace,
        SymbolKind::TypeParameter => Kind::TypeParameter,
        SymbolKind::Property => Kind::Property,
        SymbolKind::File => Kind::File,
        SymbolKind::Key => Kind::Key,
    };
    SymbolInformation {
        symbol: info.symbol.as_str().to_string(),
        kind: kind.into(),
        display_name: info.display_name,
        relationships: info
            .implements
            .into_iter()
            .map(|target| Relationship {
                symbol: target.as_str().to_string(),
                is_implementation: true,
                ..Default::default()
            })
            .chain(info.references.into_iter().map(|target| Relationship {
                symbol: target.as_str().to_string(),
                is_reference: true,
                ..Default::default()
            }))
            .collect(),
        ..Default::default()
    }
}

/// Write an absolute path as a `file://` URI. Percent-encode every byte that is not unreserved.
fn root_uri(root: &Path) -> Result<String, ScippyError> {
    let text = match root.to_str() {
        Some(text) if root.is_absolute() => text,
        _ => {
            return Err(ScippyError::InvalidRoot {
                path: root.to_path_buf(),
                reason: "the project root must be an absolute UTF-8 path".to_string(),
            });
        }
    };
    let mut uri = String::from("file://");
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(byte as char)
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    Ok(uri)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{Descriptor, IdentityBuilder, Package};

    fn sym(name: &str) -> SymbolId {
        IdentityBuilder::new(
            "scippy",
            Package {
                manager: "pip".into(),
                name: "proj".into(),
                version: "0.1".into(),
            },
        )
        .symbol(&[
            Descriptor::Namespace("m".into()),
            Descriptor::Method {
                name: name.into(),
                disambiguator: String::new(),
            },
        ])
        .unwrap()
    }

    fn occ(source: &str, needle: &str, nth: usize, symbol: SymbolId, role: Role) -> Occurrence {
        let start = source.match_indices(needle).nth(nth).unwrap().0 as u32;
        Occurrence {
            start_byte: start,
            end_byte: start + needle.len() as u32,
            symbol,
            role,
        }
    }

    fn info(symbol: SymbolId) -> SymbolInfo {
        SymbolInfo {
            display_name: "x".into(),
            symbol,
            kind: SymbolKind::Function,
            implements: Vec::new(),
            references: Vec::new(),
            decl: None,
        }
    }

    fn doc(
        path: &str,
        source: &str,
        occurrences: Vec<Occurrence>,
        symbols: Vec<SymbolInfo>,
    ) -> Document {
        Document {
            path: ProjectRelativePath::new(path).unwrap(),
            language: "Python".into(),
            source: source.into(),
            occurrences,
            symbols,
            sites: Vec::new(),
        }
    }

    fn data(documents: Vec<Document>) -> ScipInput {
        ScipInput {
            project_root: "/proj/root".into(),
            documents,
            external_symbols: vec![],
        }
    }

    /// Encode `index` and write it, as a publication does.
    fn write_index(index: ScipInput, output: &Path) -> Result<(), ScippyError> {
        write_scip(output, &encode(index)?)
    }

    #[test]
    fn kind_names_and_role_codes_round_trip() {
        for kind in SymbolKind::ALL {
            assert_eq!(SymbolKind::from_name(kind.name()), Some(kind));
            assert_eq!(kind.name(), format!("{kind:?}"));
        }
        assert_eq!(SymbolKind::from_name("Nope"), None);
        for role in [
            Role::Reference,
            Role::Definition,
            Role::Import,
            Role::ReadAccess,
        ] {
            assert_eq!(Role::from_code(role.code()), Some(role));
        }
        assert_eq!(Role::from_code("nope"), None);
    }

    fn parse(bytes: &[u8]) -> Index {
        Index::parse_from_bytes(bytes).unwrap()
    }

    #[test]
    fn writes_metadata_first_with_explicit_encodings() {
        let bytes = encode(data(vec![doc("a.py", "", vec![], vec![])])).unwrap();
        assert_eq!(bytes[0], 0x0a, "field 1 (metadata) comes first");
        let index = parse(&bytes);
        let meta = index.metadata.as_ref().unwrap();
        assert_eq!(meta.project_root, "file:///proj/root");
        assert_eq!(meta.tool_info.name, "scippy");
        assert_eq!(meta.tool_info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            meta.text_document_encoding.enum_value(),
            Ok(TextEncoding::UTF8)
        );
        let document = &index.documents[0];
        assert_eq!(
            document.position_encoding.enum_value(),
            Ok(PositionEncoding::UTF8CodeUnitOffsetFromLineStart)
        );
        assert_eq!(document.language, "Python");
        assert_eq!(document.relative_path, "a.py");
    }

    #[test]
    fn uses_typed_ranges_and_never_the_packed_range() {
        let source = "def f(x):\n    return (x +\n            x)\n";
        let f = sym("f");
        let multiline = Occurrence {
            start_byte: source.find("x +").unwrap() as u32,
            end_byte: source.rfind("x)").unwrap() as u32 + 1,
            symbol: f.clone(),
            role: Role::Reference,
        };
        let bytes = encode(data(vec![doc(
            "a.py",
            source,
            vec![occ(source, "f", 1, f.clone(), Role::Definition), multiline],
            vec![],
        )]))
        .unwrap();
        let occurrences = &parse(&bytes).documents[0].occurrences;
        assert!(
            occurrences
                .iter()
                .all(|o| o.range.is_empty() && o.enclosing_range.is_empty())
        );
        assert!(matches!(
            occurrences[0].typed_range,
            Some(Typed_range::SingleLineRange(SingleLineRange {
                line: 0,
                start_character: 4,
                end_character: 5,
                ..
            }))
        ));
        assert!(matches!(
            occurrences[1].typed_range,
            Some(Typed_range::MultiLineRange(MultiLineRange {
                start_line: 1,
                start_character: 12,
                end_line: 2,
                end_character: 13,
                ..
            }))
        ));
        assert_eq!(occurrences[0].symbol_roles, SymbolRole::Definition as i32);
        assert_eq!(occurrences[1].symbol_roles, 0);
    }

    #[test]
    fn ranges_use_utf8_byte_columns_on_non_ascii_lines() {
        // Each of "é", "日" and "🙂" is longer than one byte.
        let source = "é = '日🙂'; name = 1\nname = é\n";
        let n = sym("name");
        let bytes = encode(data(vec![doc(
            "a.py",
            source,
            vec![
                occ(source, "name", 0, n.clone(), Role::Definition),
                occ(source, "name", 1, n, Role::Reference),
            ],
            vec![],
        )]))
        .unwrap();
        let columns: Vec<_> = parse(&bytes).documents[0]
            .occurrences
            .iter()
            .map(|o| match &o.typed_range {
                Some(Typed_range::SingleLineRange(r)) => {
                    (r.line, r.start_character, r.end_character)
                }
                other => panic!("{other:?}"),
            })
            .collect();
        // Bytes before the first `name`: é(2) ' = '(3) quote(1) 日(3) 🙂(4) quote(1) ';'(1) ' '(1) = 16.
        assert_eq!(columns, [(0, 16, 20), (1, 0, 4)]);
    }

    #[test]
    fn sorts_documents_occurrences_and_symbols() {
        let source = "a b c\n";
        let (a, b, c) = (sym("a"), sym("b"), sym("c"));
        let mut scrambled = vec![
            occ(source, "c", 0, c.clone(), Role::Reference),
            occ(source, "a", 0, a.clone(), Role::Definition),
            occ(source, "b", 0, b.clone(), Role::Reference),
        ];
        // The same span with two symbols sorts by symbol.
        scrambled.push(occ(source, "c", 0, a.clone(), Role::Reference));
        let documents = vec![
            doc("z.py", "", vec![], vec![]),
            doc(
                "m/b.py",
                source,
                scrambled,
                vec![info(c), info(a.clone()), info(b)],
            ),
            doc("a.py", "", vec![], vec![]),
        ];
        let index = parse(&encode(data(documents)).unwrap());
        let paths: Vec<_> = index
            .documents
            .iter()
            .map(|d| d.relative_path.as_str())
            .collect();
        assert_eq!(paths, ["a.py", "m/b.py", "z.py"]);
        let document = &index.documents[1];
        let columns: Vec<_> = document
            .occurrences
            .iter()
            .map(|o| match &o.typed_range {
                Some(Typed_range::SingleLineRange(r)) => {
                    (r.start_character, o.symbol.rsplit('/').next().unwrap())
                }
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            columns,
            [(0, "a()."), (2, "b()."), (4, "a()."), (4, "c().")]
        );
        let symbols: Vec<_> = document.symbols.iter().map(|s| s.symbol.clone()).collect();
        let mut sorted = symbols.clone();
        sorted.sort();
        assert_eq!(symbols, sorted);
    }

    #[test]
    fn the_same_facts_in_any_order_give_the_same_bytes() {
        let source = "a b\n";
        let (a, b) = (sym("a"), sym("b"));
        let forward = data(vec![
            doc(
                "x.py",
                source,
                vec![
                    occ(source, "a", 0, a.clone(), Role::Definition),
                    occ(source, "b", 0, b.clone(), Role::Reference),
                ],
                vec![info(a.clone())],
            ),
            doc(
                "y.py",
                source,
                vec![occ(source, "a", 0, a.clone(), Role::Reference)],
                vec![],
            ),
        ]);
        let mut backward = forward.clone();
        backward.documents.reverse();
        for d in &mut backward.documents {
            d.occurrences.reverse();
        }
        assert_eq!(encode(forward).unwrap(), encode(backward).unwrap());
    }

    #[test]
    fn removes_duplicate_occurrences() {
        let source = "a\n";
        let a = sym("a");
        let one = occ(source, "a", 0, a, Role::Reference);
        let bytes = encode(data(vec![doc(
            "a.py",
            source,
            vec![one.clone(), one],
            vec![],
        )]))
        .unwrap();
        assert_eq!(parse(&bytes).documents[0].occurrences.len(), 1);
    }

    #[test]
    fn allows_two_definition_sites_in_one_document_but_not_in_two() {
        let source = "a a\n";
        let a = sym("a");
        let same_doc = doc(
            "a.py",
            source,
            vec![
                occ(source, "a", 0, a.clone(), Role::Definition),
                occ(source, "a", 1, a.clone(), Role::Definition),
            ],
            vec![],
        );
        assert_eq!(
            parse(&encode(data(vec![same_doc])).unwrap()).documents[0]
                .occurrences
                .len(),
            2
        );

        let one = doc(
            "a.py",
            source,
            vec![occ(source, "a", 0, a.clone(), Role::Definition)],
            vec![],
        );
        let two = doc(
            "b.py",
            source,
            vec![occ(source, "a", 0, a, Role::Definition)],
            vec![],
        );
        assert!(matches!(
            encode(data(vec![one, two])),
            Err(ScippyError::SymbolCollision { .. })
        ));
    }

    #[test]
    fn rejects_conflicting_symbol_records() {
        let a = sym("a");
        let other = SymbolInfo {
            kind: SymbolKind::Class,
            ..info(a.clone())
        };
        let conflict = doc("a.py", "", vec![], vec![info(a.clone()), other]);
        assert!(matches!(
            encode(data(vec![conflict])),
            Err(ScippyError::SymbolCollision { .. })
        ));

        // An identical record twice in one document is merged.
        let twice = doc("a.py", "", vec![], vec![info(a.clone()), info(a.clone())]);
        assert_eq!(
            parse(&encode(data(vec![twice])).unwrap()).documents[0]
                .symbols
                .len(),
            1
        );

        // A record in two documents is a collision.
        let (one, two) = (
            doc("a.py", "", vec![], vec![info(a.clone())]),
            doc("b.py", "", vec![], vec![info(a)]),
        );
        assert!(matches!(
            encode(data(vec![one, two])),
            Err(ScippyError::SymbolCollision { .. })
        ));
    }

    #[test]
    fn two_documents_may_use_the_same_local_id() {
        let source = "x\n";
        let local = |path| {
            doc(
                path,
                source,
                vec![occ(source, "x", 0, SymbolId::local(1), Role::Definition)],
                vec![],
            )
        };
        assert!(encode(data(vec![local("a.py"), local("b.py")])).is_ok());
    }

    #[test]
    fn rejects_duplicate_documents_and_bad_ranges() {
        let dup = data(vec![
            doc("a.py", "", vec![], vec![]),
            doc("a.py", "", vec![], vec![]),
        ]);
        assert!(matches!(
            encode(dup),
            Err(ScippyError::DuplicateDocument { .. })
        ));

        let a = sym("a");
        let bad = |start, end| {
            let o = Occurrence {
                start_byte: start,
                end_byte: end,
                symbol: a.clone(),
                role: Role::Reference,
            };
            encode(data(vec![doc("a.py", "é\n", vec![o], vec![])]))
        };
        assert!(
            matches!(bad(0, 9), Err(ScippyError::InvalidRange { .. })),
            "past the end"
        );
        assert!(
            matches!(bad(1, 2), Err(ScippyError::InvalidRange { .. })),
            "inside é"
        );
        assert!(
            matches!(bad(2, 2), Err(ScippyError::InvalidRange { .. })),
            "empty"
        );
        assert!(bad(0, 2).is_ok());
    }

    #[test]
    fn only_a_definition_may_have_an_empty_range() {
        let a = sym("a");
        let at = |start, role| {
            let o = Occurrence {
                start_byte: start,
                end_byte: start,
                symbol: a.clone(),
                role,
            };
            encode(data(vec![doc("a.py", "é\n", vec![o], vec![])]))
        };
        // A module has no name token. Its definition is an empty range.
        let bytes = at(0, Role::Definition).unwrap();
        let index = parse(&bytes);
        let occurrence = &index.documents[0].occurrences[0];
        assert_eq!(occurrence.symbol_roles, SymbolRole::Definition as i32);
        assert!(matches!(
            occurrence.typed_range,
            Some(Typed_range::SingleLineRange(ref r))
                if r.line == 0 && r.start_character == 0 && r.end_character == 0
        ));
        // An empty range must sit on a character boundary of the source text.
        assert!(matches!(
            at(1, Role::Definition),
            Err(ScippyError::InvalidRange { .. })
        ));
        assert!(matches!(
            at(0, Role::Reference),
            Err(ScippyError::InvalidRange { .. })
        ));
        assert!(matches!(
            at(0, Role::Import),
            Err(ScippyError::InvalidRange { .. })
        ));
    }

    #[test]
    fn root_uri_is_absolute_and_percent_encoded() {
        assert_eq!(
            root_uri(Path::new("/tmp/a b/ü")).unwrap(),
            "file:///tmp/a%20b/%C3%BC"
        );
        assert!(root_uri(Path::new("relative/dir")).is_err());
    }

    #[test]
    fn atomic_write_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(&out, b"old").unwrap();
        write_index(data(vec![doc("a.py", "", vec![], vec![])]), &out).unwrap();
        assert_eq!(parse(&fs::read(&out).unwrap()).documents.len(), 1);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["index.scip"]);
    }

    fn dir_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A counter that gives each of `counts` once.
    fn counts(counts: &[u64]) -> impl FnMut() -> u64 + '_ {
        let mut counts = counts.iter();
        move || *counts.next().expect("a free temporary name")
    }

    #[test]
    fn atomic_write_keeps_a_precreated_temporary_name() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(&out, b"old").unwrap();
        // The current naming, so that the write must skip this file.
        let taken = dir.path().join(temp_name(0));
        fs::write(&taken, b"sentinel").unwrap();
        write_atomic_with(&out, b"new", counts(&[0, 1])).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"new");
        assert_eq!(fs::read(&taken).unwrap(), b"sentinel");
        assert_eq!(dir_names(dir.path()), [temp_name(0), "index.scip".to_owned()]);
    }

    #[test]
    fn atomic_write_skips_a_taken_counter_name() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        // The counter gives the taken names first, so the collision happens on every run.
        let taken: Vec<_> = (7..10)
            .map(|n| {
                let p = dir.path().join(temp_name(n));
                fs::write(&p, b"sentinel").unwrap();
                p
            })
            .collect();
        let (_, temp) = create_temp(&out, counts(&[7, 8, 9, 10])).unwrap();
        assert_eq!(temp, dir.path().join(temp_name(10)));
        for p in taken {
            assert_eq!(fs::read(&p).unwrap(), b"sentinel");
        }
    }

    #[test]
    fn atomic_write_gives_up_when_every_name_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(dir.path().join(temp_name(0)), b"sentinel").unwrap();
        let Err(ScippyError::Io { path, source }) = write_atomic_with(&out, b"new", || 0) else {
            panic!("a write with no free name must fail");
        };
        assert_eq!(path, dir.path().join(temp_name(0)));
        assert_eq!(source.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!out.exists());
    }

    #[test]
    fn an_output_name_of_the_longest_length_is_written() {
        let dir = tempfile::tempdir().unwrap();
        // 255 bytes is the longest name that a file system takes. A temporary name that held it
        // would be longer, and the create would fail.
        for length in [235, 236, 245, 255] {
            let name = format!("{}.scip", "a".repeat(length - ".scip".len()));
            assert_eq!(name.len(), length);
            let out = dir.path().join(&name);
            write_scip(&out, b"one").unwrap();
            write_scip(&out, b"two").unwrap();
            assert_eq!(fs::read(&out).unwrap(), b"two");
        }
        assert_eq!(dir_names(dir.path()).len(), 4);
    }

    #[test]
    fn an_error_names_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // The folder does not exist, so the create of the temporary file fails.
        let missing = dir.path().join("none").join("index.scip");
        let Err(ScippyError::Io { path, .. }) = write_scip(&missing, b"x") else {
            panic!("a missing folder must fail");
        };
        assert_eq!(path.parent(), missing.parent());
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(".scippy-tmp-"), "{name}");
        // The rename fails: a folder holds the output name. The message names both paths.
        let out = dir.path().join("index.scip");
        fs::create_dir(&out).unwrap();
        let Err(error) = write_scip(&out, b"x") else {
            panic!("a folder cannot be replaced by a file");
        };
        let text = error.to_string();
        assert!(text.contains(".scippy-tmp-"), "{text}");
        assert!(text.contains(&out.display().to_string()), "{text}");
    }

    #[test]
    fn the_folder_sync_reports_a_failure_and_accepts_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        sync_parent(&dir.path().join("index.scip")).unwrap();
        let Err(ScippyError::Io { path, .. }) = sync_parent(&dir.path().join("none/index.scip"))
        else {
            panic!("a missing folder cannot be synced");
        };
        assert_eq!(path, dir.path().join("none"));
        // A bare file name means the current folder.
        sync_parent(Path::new("index.scip")).unwrap();
    }

    #[test]
    fn a_failed_rename_keeps_the_destination_and_removes_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be replaced by a file, so the rename fails.
        let out = dir.path().join("index.scip");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("keep"), b"old").unwrap();
        assert!(matches!(
            write_scip(&out, b"new"),
            Err(ScippyError::Io { .. })
        ));
        assert_eq!(fs::read(out.join("keep")).unwrap(), b"old");
        assert_eq!(dir_names(dir.path()), ["index.scip"]);
    }

    #[test]
    fn concurrent_writes_each_give_one_complete_payload() {
        let dir = tempfile::tempdir().unwrap();
        let handles: Vec<_> = (0..16u8)
            .map(|i| {
                let out = dir.path().join(format!("out-{}.scip", i % 4));
                std::thread::spawn(move || {
                    let payload = vec![i; 64 * 1024];
                    write_scip(&out, &payload).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        for k in 0..4u8 {
            let got = fs::read(dir.path().join(format!("out-{k}.scip"))).unwrap();
            assert_eq!(got.len(), 64 * 1024);
            assert!(got.iter().all(|b| *b == got[0]));
            assert_eq!(got[0] % 4, k);
        }
        assert_eq!(dir_names(dir.path()).len(), 4);
    }

    #[test]
    fn a_failed_open_removes_no_file_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none").join("index.scip");
        assert!(write_scip(&missing, b"x").is_err());
        assert!(dir_names(dir.path()).is_empty());
    }

    #[test]
    fn a_failed_write_leaves_the_old_output_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("index.scip");
        fs::write(&out, b"old").unwrap();
        // A collision stops the run before any file operation.
        let source = "a\n";
        let (a, b) = (sym("a"), sym("a"));
        let (one, two) = (
            doc(
                "a.py",
                source,
                vec![occ(source, "a", 0, a, Role::Definition)],
                vec![],
            ),
            doc(
                "b.py",
                source,
                vec![occ(source, "a", 0, b, Role::Definition)],
                vec![],
            ),
        );
        assert!(write_index(data(vec![one, two]), &out).is_err());
        assert_eq!(fs::read(&out).unwrap(), b"old");
        // A missing directory fails without a temporary file.
        let missing = dir.path().join("none").join("index.scip");
        assert!(matches!(
            write_index(data(vec![]), &missing),
            Err(ScippyError::Io { .. })
        ));
    }

    #[test]
    fn writes_each_external_symbol_once_in_symbol_order() {
        let mut one = data(vec![doc("a.py", "", vec![], vec![])]);
        one.external_symbols = vec![info(sym("b")), info(sym("a")), info(sym("b"))];
        let index = parse(&encode(one).unwrap());
        let names: Vec<&str> = index
            .external_symbols
            .iter()
            .map(|s| s.symbol.as_str())
            .collect();
        assert_eq!(names, [sym("a").as_str(), sym("b").as_str()]);
        assert!(index.documents[0].symbols.is_empty());
    }

    #[test]
    fn rejects_conflicting_external_symbol_records() {
        let mut one = data(vec![doc("a.py", "", vec![], vec![])]);
        let mut other = info(sym("a"));
        other.display_name = "other".into();
        one.external_symbols = vec![info(sym("a")), other];
        assert!(matches!(
            encode(one),
            Err(ScippyError::SymbolCollision { .. })
        ));
    }
}
