//! The encoder: turn the facts of a run into SCIP bytes.
//!
//! The encoder reads the [`Snapshot`] and the text of each document. It writes everything in a
//! fixed order, so the same facts give the same bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use protobuf::Message;
use scip::types::{
    Document, Index, Metadata, MultiLineRange, Occurrence, PositionEncoding, ProtocolVersion,
    Relationship, SingleLineRange, SymbolInformation, SymbolRole, TextEncoding, ToolInfo,
    occurrence::Typed_range, symbol_information::Kind as ScipKind,
};

use scippy_model::{
    AmbiguityKind, EdgeKind, EntityId, FileFacts, FileStatus, Kind, LineIndex, Outcome, OutsideId,
    ProjectRelativePath, Range, ReferenceUse, Role, Snapshot, Span, SymbolKind, Target,
};

use crate::error::ScipError;

/// The text of each document, by path.
pub type Texts = BTreeMap<ProjectRelativePath, Arc<str>>;

/// Encode the index of the project at `root`, which is the absolute path of the project. `texts`
/// holds the text of each indexed file.
///
/// - A site is a definition. The module of a document has no name in the text, so its definition
///   is the empty range at the start.
/// - A resolved reference is an occurrence of its target. A union is one occurrence of each
///   candidate, all at one range: SCIP allows this. A tie and an unresolved reference have none.
/// - A method that overrides others, and a type that implements an interface, have an
///   `is_implementation` relationship to each.
pub fn encode(root: &Path, snapshot: &Snapshot, texts: &Texts) -> Result<Vec<u8>, ScipError> {
    index(root, snapshot, texts)?
        .write_to_bytes()
        .map_err(|e| ScipError::Serialize(e.to_string()))
}

fn index(root: &Path, snapshot: &Snapshot, texts: &Texts) -> Result<Index, ScipError> {
    let mut implements: BTreeMap<EntityId, BTreeSet<&str>> = BTreeMap::new();
    for edge in &snapshot.edges {
        if let (
            EdgeKind::Override | EdgeKind::Implementation,
            Some(Target::Entity(from)),
            Some(to),
        ) = (edge.kind, edge.from, edge.to.target())
        {
            let bases = implements.entry(from).or_default();
            bases.insert(symbol(snapshot, *to));
        }
    }
    let mut symbols: Vec<Vec<SymbolInformation>> = vec![Vec::new(); snapshot.files.len()];
    for (id, entity) in (0..).map(EntityId).zip(&snapshot.entities) {
        let bases = implements.get(&id).into_iter().flatten();
        symbols[entity.file.0 as usize].push(SymbolInformation {
            relationships: bases
                .map(|base| Relationship {
                    symbol: (*base).to_owned(),
                    is_implementation: true,
                    ..Default::default()
                })
                .collect(),
            ..information(&entity.symbol, &entity.kind, &entity.name)
        });
    }
    let mut files: Vec<_> = snapshot
        .files
        .iter()
        .zip(symbols)
        .filter(|(file, _)| file.status == FileStatus::Indexed)
        .collect();
    files.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    let mut outside: BTreeSet<OutsideId> = BTreeSet::new();
    let mut documents = Vec::with_capacity(files.len());
    for (file, mut symbols) in files {
        symbols.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        documents.push(Document {
            language: file.language.clone().unwrap_or_default(),
            relative_path: file.path.as_str().to_owned(),
            occurrences: occurrences(snapshot, file, texts, &mut outside)?,
            symbols,
            position_encoding: PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into(),
            ..Default::default()
        });
    }
    let mut external_symbols: Vec<SymbolInformation> = outside
        .into_iter()
        .map(|id| &snapshot.outside[id.0 as usize])
        .map(|o| information(&o.key, &o.kind, &o.name))
        .collect();
    external_symbols.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    Ok(Index {
        metadata: Some(Metadata {
            version: ProtocolVersion::UnspecifiedProtocolVersion.into(),
            tool_info: Some(ToolInfo {
                name: "scippy".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                ..Default::default()
            })
            .into(),
            project_root: root_uri(root)?,
            text_document_encoding: TextEncoding::UTF8.into(),
            ..Default::default()
        })
        .into(),
        documents,
        external_symbols,
        ..Default::default()
    })
}

fn symbol(snapshot: &Snapshot, target: Target) -> &str {
    match target {
        Target::Entity(id) => &snapshot.entities[id.0 as usize].symbol,
        Target::Outside(id) => &snapshot.outside[id.0 as usize].key,
    }
}

/// The occurrences of a file, sorted by range, symbol, and role. `outside` gets the outside
/// entities that a resolved reference names.
fn occurrences(
    snapshot: &Snapshot,
    file: &FileFacts,
    texts: &Texts,
    outside: &mut BTreeSet<OutsideId>,
) -> Result<Vec<Occurrence>, ScipError> {
    let text = texts.get(&file.path).map_or("", |text| text);
    let invalid = |span: Span, reason| ScipError::InvalidRange {
        path: file.path.as_str().to_owned(),
        start_byte: span.start,
        end_byte: span.end,
        reason,
    };
    if text.len() > i32::MAX as usize {
        let none = Span::default();
        return Err(invalid(none, "source text is larger than 2 GiB"));
    }
    let lines = LineIndex::new(text);
    let mut found: BTreeSet<(Range, &str, Role)> = BTreeSet::new();
    for site in &file.sites {
        // Only a definition can have an empty range, such as the one of a module.
        let range = if site.name.is_empty() {
            lines.point(site.name.start)
        } else {
            lines.range(site.name.start, site.name.end)
        };
        let range = range.map_err(|reason| invalid(site.name, reason))?;
        let name = symbol(snapshot, Target::Entity(site.entity));
        found.insert((range, name, Role::Definition));
    }
    for reference in &file.references {
        let role = match reference.usage {
            // The site of the declaration gives the occurrence.
            ReferenceUse::Definition => continue,
            ReferenceUse::Embed => Role::ReadAccess,
            ReferenceUse::Import => Role::Import,
            ReferenceUse::Link | ReferenceUse::Use => Role::Reference,
        };
        let targets = match &reference.outcome {
            Outcome::Resolved { target } => std::slice::from_ref(target),
            Outcome::Ambiguous {
                candidates,
                kind: AmbiguityKind::Union,
                ..
            } => candidates.as_slice(),
            Outcome::Ambiguous { .. } | Outcome::Unresolved { .. } => continue,
        };
        outside.extend(targets.iter().filter_map(|target| match target {
            Target::Outside(id) => Some(*id),
            Target::Entity(_) => None,
        }));
        // A reference with an empty span has no token to mark.
        if reference.span.is_empty() {
            continue;
        }
        let range = lines
            .range(reference.span.start, reference.span.end)
            .map_err(|reason| invalid(reference.span, reason))?;
        for target in targets {
            found.insert((range, symbol(snapshot, *target), role));
        }
    }
    Ok(found.into_iter().map(occurrence).collect())
}

fn occurrence((range, symbol, role): (Range, &str, Role)) -> Occurrence {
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
    Occurrence {
        symbol: symbol.to_owned(),
        symbol_roles: roles,
        typed_range: Some(typed),
        ..Default::default()
    }
}

/// The information of a symbol. The label of the kind is the name of a [`SymbolKind`].
fn information(symbol: &str, kind: &Kind, name: &str) -> SymbolInformation {
    let kind = kind.label.as_ref();
    let kind = kind.and_then(|label| SymbolKind::from_name(label.as_str()));
    let kind = match kind.unwrap_or(SymbolKind::Unspecified) {
        SymbolKind::Unspecified => ScipKind::UnspecifiedKind,
        SymbolKind::Module => ScipKind::Module,
        SymbolKind::Class => ScipKind::Class,
        SymbolKind::Function => ScipKind::Function,
        SymbolKind::Method => ScipKind::Method,
        SymbolKind::Variable => ScipKind::Variable,
        SymbolKind::Constant => ScipKind::Constant,
        SymbolKind::Field => ScipKind::Field,
        SymbolKind::Parameter => ScipKind::Parameter,
        SymbolKind::Interface => ScipKind::Interface,
        SymbolKind::Enum => ScipKind::Enum,
        SymbolKind::EnumMember => ScipKind::EnumMember,
        SymbolKind::TypeAlias => ScipKind::TypeAlias,
        SymbolKind::Namespace => ScipKind::Namespace,
        SymbolKind::TypeParameter => ScipKind::TypeParameter,
        SymbolKind::Property => ScipKind::Property,
        SymbolKind::File => ScipKind::File,
        SymbolKind::Key => ScipKind::Key,
    };
    SymbolInformation {
        symbol: symbol.to_owned(),
        kind: kind.into(),
        display_name: name.to_owned(),
        ..Default::default()
    }
}

/// Write an absolute path as a `file://` URI. Percent-encode every byte that is not unreserved.
fn root_uri(root: &Path) -> Result<String, ScipError> {
    let text = match root.to_str() {
        Some(text) if root.is_absolute() => text,
        _ => {
            return Err(ScipError::InvalidRoot {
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
    use scippy_model::{
        BaseKind, Candidates, DeclKind, Edge, Entity, EntityKey, EntityOriginKey, FileIx, KeyPart,
        LossReason, OutsideEntity, Reference, RunInfo, Site,
    };

    use super::*;

    /// A project under construction. An entity has the symbol that its name gives.
    struct World {
        snapshot: Snapshot,
        texts: Texts,
    }

    fn kind(kind: SymbolKind) -> Kind {
        Kind::new(BaseKind::Other).with_label(kind.name())
    }

    impl World {
        fn new(files: &[(&str, &str)]) -> Self {
            let path = |p: &str| ProjectRelativePath::new(p).unwrap();
            let file = |(p, text): &(&str, &str)| FileFacts {
                path: path(p),
                status: FileStatus::Indexed,
                pack: Some("python".into()),
                language: Some("Python".into()),
                sha256: None,
                size: Some(text.len() as u64),
                stale: false,
                references: Vec::new(),
                sites: Vec::new(),
            };
            Self {
                snapshot: Snapshot {
                    run: RunInfo::default(),
                    files: files.iter().map(file).collect(),
                    entities: Vec::new(),
                    outside: Vec::new(),
                    edges: Vec::new(),
                    losses: Vec::new(),
                    diagnostics: Vec::new(),
                },
                texts: files.iter().map(|(p, t)| (path(p), (*t).into())).collect(),
            }
        }

        /// The span of the nth `needle` in the text of a file.
        fn span(&self, file: usize, needle: &str, nth: usize) -> Span {
            let text = &self.texts[&self.snapshot.files[file].path];
            let start = text.match_indices(needle).nth(nth).unwrap().0 as u32;
            Span::new(start, start + needle.len() as u32)
        }

        /// Declare an entity with one site at `name`.
        fn define(&mut self, file: usize, symbol: &str, name: Span) -> EntityId {
            let id = EntityId(self.snapshot.entities.len() as u32);
            self.snapshot.entities.push(Entity {
                key: EntityKey {
                    origin: EntityOriginKey {
                        pack: "python".into(),
                        package: None,
                    },
                    parents: Vec::new(),
                    own: KeyPart::new("term", symbol),
                },
                kind: kind(SymbolKind::Function),
                name: symbol.to_owned(),
                symbol: symbol.to_owned(),
                file: FileIx(file as u32),
                declaration: None,
                container: None,
                digests: None,
                family: "code".into(),
            });
            self.site(file, id, name);
            id
        }

        fn site(&mut self, file: usize, entity: EntityId, name: Span) {
            self.snapshot.files[file].sites.push(Site {
                entity,
                kind: DeclKind::Function,
                name,
                extent: name,
                body: None,
                container: None,
            });
        }

        fn refer(
            &mut self,
            file: usize,
            span: Span,
            usage: ReferenceUse,
            outcome: Outcome<Target>,
        ) {
            self.snapshot.files[file].references.push(Reference {
                span,
                usage,
                kind: None,
                outcome,
            });
        }

        fn encode(&self) -> Result<Vec<u8>, ScipError> {
            encode(Path::new("/proj/root"), &self.snapshot, &self.texts)
        }

        fn index(&self) -> Index {
            Index::parse_from_bytes(&self.encode().unwrap()).unwrap()
        }
    }

    fn to(id: EntityId) -> Outcome<Target> {
        Outcome::resolved(Target::Entity(id))
    }

    fn several(ids: &[EntityId], kind: AmbiguityKind) -> Outcome<Target> {
        let targets = ids.iter().map(|id| Target::Entity(*id)).collect();
        Outcome::Ambiguous {
            candidates: Candidates::new(targets).unwrap(),
            kind,
            unordered: false,
        }
    }

    /// The occurrences of a document as (line, start, end, symbol, roles).
    fn rows(document: &Document) -> Vec<(i32, i32, i32, &str, i32)> {
        let row = |o: &Occurrence| match &o.typed_range {
            Some(Typed_range::SingleLineRange(r)) => (r.line, r.start_character, r.end_character),
            other => panic!("{other:?}"),
        };
        let rows = document.occurrences.iter();
        rows.map(|o| {
            let (line, start, end) = row(o);
            (line, start, end, &*o.symbol, o.symbol_roles)
        })
        .collect()
    }

    const DEFINITION: i32 = SymbolRole::Definition as i32;

    #[test]
    fn writes_metadata_first_with_explicit_encodings() {
        let world = World::new(&[("a.py", "")]);
        let bytes = world.encode().unwrap();
        assert_eq!(bytes[0], 0x0a, "field 1 (metadata) comes first");
        let index = world.index();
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
        let mut world = World::new(&[("a.py", source)]);
        let f = world.define(0, "f", world.span(0, "f(", 0));
        let whole = Span::new(
            world.span(0, "x +", 0).start,
            world.span(0, "x)", 1).start + 1,
        );
        world.refer(0, whole, ReferenceUse::Use, to(f));
        let index = world.index();
        let occurrences = &index.documents[0].occurrences;
        assert!(
            occurrences
                .iter()
                .all(|o| o.range.is_empty() && o.enclosing_range.is_empty())
        );
        assert!(matches!(
            occurrences[0].typed_range,
            Some(Typed_range::SingleLineRange(_))
        ));
        let Some(Typed_range::MultiLineRange(r)) = &occurrences[1].typed_range else {
            panic!("{:?}", occurrences[1]);
        };
        assert_eq!((r.start_line, r.start_character), (1, 12));
        assert_eq!((r.end_line, r.end_character), (2, 13));
    }

    #[test]
    fn ranges_use_utf8_byte_columns_on_non_ascii_lines() {
        // Each of "é", "日" and "🙂" is longer than one byte.
        let mut world = World::new(&[("a.py", "é = '日🙂'; name = 1\nname = é\n")]);
        let n = world.define(0, "n", world.span(0, "name", 0));
        world.refer(0, world.span(0, "name", 1), ReferenceUse::Use, to(n));
        // Bytes before the first `name`: é(2) ' = '(3) quote(1) 日(3) 🙂(4) quote(1) ';'(1) ' '(1) = 16.
        assert_eq!(
            rows(&world.index().documents[0]),
            [(0, 16, 20, "n", DEFINITION), (1, 0, 4, "n", 0)]
        );
    }

    #[test]
    fn everything_has_a_fixed_order() {
        let mut world = World::new(&[("z.py", ""), ("m/b.py", "a b c\n"), ("a.py", "")]);
        let c = world.define(1, "c", world.span(1, "c", 0));
        let a = world.define(1, "a", world.span(1, "a", 0));
        world.refer(1, world.span(1, "b", 0), ReferenceUse::Use, to(c));
        world.refer(1, world.span(1, "b", 0), ReferenceUse::Use, to(a));
        // The same fact twice is one occurrence.
        world.refer(1, world.span(1, "b", 0), ReferenceUse::Use, to(a));
        let index = world.index();
        let paths: Vec<_> = index.documents.iter().map(|d| &*d.relative_path).collect();
        assert_eq!(paths, ["a.py", "m/b.py", "z.py"]);
        let document = &index.documents[1];
        assert_eq!(
            rows(document),
            [
                (0, 0, 1, "a", DEFINITION),
                (0, 2, 3, "a", 0),
                (0, 2, 3, "c", 0),
                (0, 4, 5, "c", DEFINITION),
            ]
        );
        let symbols: Vec<_> = document.symbols.iter().map(|s| &*s.symbol).collect();
        assert_eq!(symbols, ["a", "c"]);
    }

    #[test]
    fn the_use_of_a_reference_gives_its_role() {
        let mut world = World::new(&[("a.py", "a b c d e\n")]);
        let a = world.define(0, "a", world.span(0, "a", 0));
        for (name, usage) in [
            ("a", ReferenceUse::Definition),
            ("b", ReferenceUse::Import),
            ("c", ReferenceUse::Embed),
            ("d", ReferenceUse::Link),
        ] {
            world.refer(0, world.span(0, name, 0), usage, to(a));
        }
        // A reference with an empty span has no token.
        world.refer(0, Span::new(8, 8), ReferenceUse::Use, to(a));
        assert_eq!(
            rows(&world.index().documents[0]),
            [
                (0, 0, 1, "a", DEFINITION),
                (0, 2, 3, "a", SymbolRole::Import as i32),
                (0, 4, 5, "a", SymbolRole::ReadAccess as i32),
                (0, 6, 7, "a", 0),
            ]
        );
    }

    #[test]
    fn a_union_has_an_occurrence_of_each_candidate_and_a_tie_has_none() {
        let mut world = World::new(&[("a.py", "a b c d\n")]);
        let a = world.define(0, "a", world.span(0, "a", 0));
        let b = world.define(0, "b", world.span(0, "b", 0));
        let union = several(&[a, b], AmbiguityKind::Union);
        world.refer(0, world.span(0, "c", 0), ReferenceUse::Use, union);
        let tie = several(&[a, b], AmbiguityKind::Competing);
        world.refer(0, world.span(0, "d", 0), ReferenceUse::Use, tie);
        assert_eq!(
            rows(&world.index().documents[0])[2..],
            [(0, 4, 5, "a", 0), (0, 4, 5, "b", 0)]
        );
    }

    #[test]
    fn an_override_implements_its_bases_and_only_a_named_outside_entity_is_external() {
        let mut world = World::new(&[("a.py", "a b c d\n"), ("lost.py", "")]);
        let a = world.define(0, "a", world.span(0, "a", 0));
        let b = world.define(0, "b", world.span(0, "b", 0));
        world.snapshot.edges.push(Edge {
            kind: EdgeKind::Override,
            file: FileIx(0),
            span: None,
            from: Some(Target::Entity(b)),
            to: to(a),
            link: None,
        });
        for name in ["z", "y", "unused"] {
            world.snapshot.outside.push(OutsideEntity {
                key: name.to_owned(),
                kind: kind(SymbolKind::Class),
                name: name.to_owned(),
            });
        }
        for (name, id) in [("c", 0), ("d", 1)] {
            let target = Outcome::resolved(Target::Outside(OutsideId(id)));
            world.refer(0, world.span(0, name, 0), ReferenceUse::Use, target);
        }
        world.snapshot.files[1].status = FileStatus::Lost(LossReason::InvalidUtf8);
        let index = world.index();
        assert_eq!(index.documents.len(), 1, "a lost file is no document");
        let [a, b] = &index.documents[0].symbols[..] else {
            panic!("two symbols");
        };
        assert!(a.relationships.is_empty());
        assert_eq!(b.relationships[0].symbol, "a");
        assert!(b.relationships[0].is_implementation);
        let external: Vec<_> = index.external_symbols.iter().map(|s| &*s.symbol).collect();
        assert_eq!(external, ["y", "z"]);
        assert_eq!(index.external_symbols[0].kind, ScipKind::Class.into());
    }

    #[test]
    fn a_range_outside_the_text_is_an_error() {
        let refer = |start, end| {
            let mut world = World::new(&[("a.py", "é\n")]);
            let a = world.define(0, "a", Span::new(0, 0));
            world.refer(0, Span::new(start, end), ReferenceUse::Use, to(a));
            world.encode()
        };
        assert!(
            matches!(refer(0, 9), Err(ScipError::InvalidRange { .. })),
            "past the end"
        );
        assert!(
            matches!(refer(1, 2), Err(ScipError::InvalidRange { .. })),
            "inside é"
        );
        assert!(refer(0, 2).is_ok());
    }

    #[test]
    fn a_module_is_defined_by_an_empty_range() {
        let mut world = World::new(&[("a.py", "é\n")]);
        let a = world.define(0, "a", Span::new(0, 0));
        assert_eq!(
            rows(&world.index().documents[0]),
            [(0, 0, 0, "a", DEFINITION)]
        );
        // The range must sit on a character boundary of the text.
        world.site(0, a, Span::new(1, 1));
        assert!(matches!(
            world.encode(),
            Err(ScipError::InvalidRange { .. })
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
}
