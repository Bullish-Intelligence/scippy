//! File facts are immutable, and a hand-written producer can make them without a syntax tree.
//! The same resolver reads those facts and the facts of a parsed file.

use std::sync::Arc;

use scippy_engine::{
    DefDraft, Drafts, FileFacts, Grammar, Grammars, ImportDraft, Inventory, LinkedFacts, Outcome,
    Pack, PackSource, ParsedFiles, RawFile, Ref, RefKind, Span, Target, Written,
};
use scippy_model::{DeclKind, ProjectRelativePath, Role};

fn raw(files: &[(&str, &str)]) -> Vec<RawFile> {
    files
        .iter()
        .map(|(path, text)| RawFile {
            path: ProjectRelativePath::new(path).expect("a project path"),
            bytes: text.as_bytes().to_vec(),
        })
        .collect()
}

fn pack() -> Arc<Pack> {
    let table = "[pack]\nid = \"hand\"\nname = \"Hand\"\ngrammar = \"python\"\nextensions = [\".py\"]\nqueries = []\n\n[paths]\nseparator = \".\"\nclimb = \".\"\ntemplates = [\"{path}.py\", \"{path}/__init__.py\"]\npackage_file = \"__init__.py\"\nsteps = [\"roots\"]\nimplicit_roots = [\"\"]\n";
    let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
    Arc::new(
        Pack::load(
            &PackSource {
                table: table.to_owned(),
                queries: Vec::new(),
                builtin_classes: None,
            },
            &grammars,
        )
        .expect("the data pack loads"),
    )
}

#[test]
fn handwritten_facts_use_the_same_resolver_as_parsed_facts() {
    let lib_text = "class Thing:\n    pass\n";
    let main_text = "from lib import Thing\nThing\n";
    let lib = FileFacts::from_drafts(
        lib_text,
        Drafts {
            defs: vec![DefDraft {
                kind: DeclKind::Class,
                name_span: Span { start: 6, end: 11 },
                extent: Span {
                    start: 0,
                    end: lib_text.len() as u32,
                },
                body: Some(Span {
                    start: 17,
                    end: lib_text.len() as u32,
                }),
                visible: None,
                owner: None,
                member_of: None,
                also_reference: false,
                redeclares: false,
                unnamed: false,
                hidden_in_head: false,
                outward: false,
                written: Written::default(),
                range: Default::default(),
                namespace: None,
            }],
            ..Drafts::default()
        },
    );
    let main = FileFacts::from_drafts(
        main_text,
        Drafts {
            imports: vec![ImportDraft {
                named_by_target: false,
                name_span: Span { start: 16, end: 21 },
                whole: Span { start: 0, end: 21 },
                module: "lib".to_owned(),
                item: Some(Span { start: 16, end: 21 }),
            }],
            refs: vec![Ref {
                span: Span { start: 22, end: 27 },
                name: "Thing".to_owned(),
                namespace: 0,
                kind: RefKind::Plain,
            }],
            ..Drafts::default()
        },
    );
    let inventory = Inventory::new(pack(), raw(&[("lib.py", lib_text), ("main.py", main_text)]))
        .expect("unique paths");
    // No syntax tree and no `Inventory::parse`: only the hand-written facts enter the resolver.
    let parsed = ParsedFiles::from_facts(&inventory, vec![lib, main]).expect("two fact sets");
    let linked = LinkedFacts::link(parsed);
    let main_id = inventory.id_of("main.py").expect("main");
    let lib_id = inventory.id_of("lib.py").expect("lib");
    let refs: Vec<_> = linked.references(main_id).iter().collect();
    assert_eq!(refs.len(), 2, "the import item and the use");
    for one in refs {
        let site = linked.site(main_id, one);
        let Outcome::Resolved(Target::Entity(entity)) = one.outcome() else {
            panic!("unresolved: {:?}", one.outcome());
        };
        let declaration = linked.declaration(entity.sites()[0]).expect("declared");
        assert_eq!(declaration.name, "Thing");
        assert_eq!(entity.sites()[0].file(), lib_id);
        if site.role == Role::Reference {
            assert_eq!(site.text, "Thing");
        }
    }
}
