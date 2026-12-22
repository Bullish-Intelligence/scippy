use scippy_model::{
    BaseKind, Code, Entity, EntityId, EntityKey, EntityOriginKey, FactSpan, FileFacts, FileStatus,
    KeyPart, Kind, Outcome, PackageKey, Reference, Role, RunInfo, Site, Snapshot, Target,
};
use scippy_scip::{Descriptor, NameHook, SymbolTable, encode_snapshot, symbol_of};

fn entity(name: &str, kind: BaseKind, ns: &str) -> Entity {
    Entity {
        key: EntityKey {
            origin: EntityOriginKey {
                pack: "python".into(),
                root: String::new(),
                package: Some(PackageKey {
                    manager: "pip".into(),
                    name: "demo".into(),
                    version: "0.1".into(),
                }),
            },
            parents: vec![KeyPart::new("namespace", "pkg")],
            own: KeyPart::new(ns, name),
        },
        kind: Kind::new(kind),
        name: name.into(),
        container: None,
        digests: None,
        family: Code::from("code"),
    }
}

fn snapshot() -> Snapshot {
    Snapshot {
        run: RunInfo {
            tool_version: "test".into(),
            project_root: "/project".into(),
            options: String::new(),
        },
        units: vec![],
        files: vec![FileFacts {
            path: scippy_model::ProjectRelativePath::new("a.py").unwrap(),
            pack: Some("python".into()),
            status: FileStatus::Indexed {
                repaired: false,
                partial: false,
            },
            sha256: None,
            source: Some("x = y\n".into()),
            stale: false,
            references: vec![Reference {
                span: FactSpan::new(4, 5),
                role: Role::Reference,
                outcome: Outcome::Resolved(Target::Entity(EntityId(1))),
                route: None,
            }],
            sites: vec![
                Site {
                    entity: EntityId(0),
                    name: FactSpan::new(0, 1),
                    extent: FactSpan::new(0, 5),
                    body: None,
                },
                Site {
                    entity: EntityId(1),
                    name: FactSpan::new(4, 5),
                    extent: FactSpan::new(4, 5),
                    body: None,
                },
            ],
        }],
        entities: vec![
            entity("x", BaseKind::Variable, "term"),
            entity("y", BaseKind::Variable, "term"),
        ],
        outside: vec![],
        relations: vec![],
        losses: vec![],
        diagnostics: vec![],
    }
}

struct Hook;
impl NameHook for Hook {
    fn name(&self, entity: &Entity) -> Option<Vec<Descriptor>> {
        (entity.name == "y").then(|| {
            vec![
                Descriptor::Namespace("custom".into()),
                Descriptor::Term("why".into()),
            ]
        })
    }
}

#[test]
fn a_symbol_comes_from_the_key_and_the_symbols_table() {
    let method = entity("run", BaseKind::Method, "method");
    let table = SymbolTable::from_pairs([("function", "method"), ("class", "type")]);
    let symbol = symbol_of(&method, &table, None).unwrap();
    assert!(
        symbol.as_str().contains("pkg/run()."),
        "{}",
        symbol.as_str()
    );
    let y = entity("y", BaseKind::Variable, "term");
    let default = symbol_of(&y, &SymbolTable::default(), None).unwrap();
    let hooked = symbol_of(&y, &SymbolTable::default(), Some(&Hook)).unwrap();
    assert_ne!(default, hooked);
    assert!(
        hooked.as_str().contains("custom/why."),
        "{}",
        hooked.as_str()
    );
}

#[test]
fn encoding_is_identical_for_different_allocation_orders() {
    let one = snapshot();
    let mut two = snapshot();
    two.entities.reverse();
    for file in &mut two.files {
        for site in &mut file.sites {
            site.entity = EntityId(1 - site.entity.0);
        }
        for reference in &mut file.references {
            if let Outcome::Resolved(Target::Entity(id)) = &mut reference.outcome {
                *id = EntityId(1 - id.0);
            }
        }
    }
    let table = SymbolTable::default();
    let a = encode_snapshot(&one, &table, None).unwrap();
    let b = encode_snapshot(&two, &table, None).unwrap();
    assert_eq!(a, b);
}
