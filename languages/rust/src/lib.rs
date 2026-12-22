//! The Rust language pack, tier 1: data in `packs/rust` and the project model glue.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use scippy_core::{
    DeclKind, Descriptor, Engine, EngineLanguage, ExternalIdentity, Identity, LanguagePack,
    Manifest, NativeAnalysis, NativeInput, NativeOutput, Package, PrepareError, PreparedPack,
    ProjectModel, ProjectRelativePath, Reach, RootMode, Scope, SymbolKind, analyze_with_engine,
};
use scippy_engine::{Grammar, Grammars, Pack, PackSource};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/pack_embedded.rs"));
}

pub struct RustPack;

fn pack_source() -> PackSource {
    embedded::pack_source()
}

fn pack() -> Result<&'static Arc<Pack>, &'static str> {
    static PACK: OnceLock<Result<Arc<Pack>, String>> = OnceLock::new();
    PACK.get_or_init(|| {
        let grammars = Grammars::new().with("rust", Grammar::new(tree_sitter_rust::LANGUAGE));
        let source = pack_source();
        Pack::load(&source, &grammars)
            .map(Arc::new)
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(String::as_str)
}

impl LanguagePack for RustPack {
    fn id(&self) -> &'static str {
        "rust"
    }
    fn scip_language(&self) -> &'static str {
        "Rust"
    }
    fn accepts(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "rs")
    }
    fn engine(&self) -> Option<Engine<'_>> {
        Some(Engine::Native(self))
    }
    fn prepare(&self, _: &Path, _: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        let pack = pack().map_err(|message| PrepareError {
            pack: self.id(),
            message: format!("the embedded pack does not load: {message}"),
        })?;
        Ok(Box::new(Prepared(Arc::clone(pack))))
    }
}

impl NativeAnalysis for RustPack {
    fn default_package(&self) -> Package {
        Package {
            manager: "cargo".into(),
            name: "workspace".into(),
            version: String::new(),
        }
    }
    fn project_model(
        &self,
        _: &Path,
        _: &[ProjectRelativePath],
        _: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        Box::new(Model)
    }
}

struct Model;

/// The whole path of the file. Two files never share a module path: a crate can have both
/// `src/lib.rs` and `src/main.rs`, and a symbol that two files declare stops the index.
fn module_descriptors(path: &ProjectRelativePath) -> Vec<Descriptor> {
    let p = path.as_str();
    let p = p.strip_suffix(".rs").unwrap_or(p);
    p.split('/')
        .map(|s| Descriptor::Namespace(s.to_owned()))
        .collect()
}

fn symbol_kind(kind: DeclKind) -> SymbolKind {
    match kind {
        DeclKind::Function => SymbolKind::Function,
        DeclKind::Class => SymbolKind::Class,
        DeclKind::Parameter => SymbolKind::Parameter,
        DeclKind::Module => SymbolKind::Module,
        _ => SymbolKind::Variable,
    }
}

impl ProjectModel for Model {
    fn module_identity(&self, path: &ProjectRelativePath) -> Option<Identity> {
        let descriptors = module_descriptors(path);
        let name = descriptors.last().and_then(|d| match d {
            Descriptor::Namespace(n) => Some(n.clone()),
            _ => None,
        })?;
        Some(Identity {
            reach: Reach::Global,
            descriptors,
            kind: SymbolKind::Module,
            display_name: name,
        })
    }
    fn identity(
        &self,
        path: &ProjectRelativePath,
        scopes: &[Scope],
        declaration: &Scope,
        _: &[Scope],
    ) -> Identity {
        let mut descriptors = module_descriptors(path);
        let local = scopes.iter().any(|s| s.kind == DeclKind::Function);
        for s in scopes {
            descriptors.push(Descriptor::Method {
                name: s.name.clone(),
                disambiguator: String::new(),
            });
        }
        descriptors.push(match declaration.kind {
            DeclKind::Function => Descriptor::Method {
                name: declaration.name.clone(),
                disambiguator: String::new(),
            },
            DeclKind::Class => Descriptor::Type(declaration.name.clone()),
            DeclKind::Parameter => Descriptor::Parameter(declaration.name.clone()),
            _ => Descriptor::Term(declaration.name.clone()),
        });
        Identity {
            reach: if local {
                Reach::Document
            } else {
                Reach::Global
            },
            descriptors,
            kind: symbol_kind(declaration.kind),
            display_name: declaration.name.clone(),
        }
    }
    fn reads_siblings(&self) -> bool {
        false
    }
}

struct Prepared(Arc<Pack>);

impl PreparedPack for Prepared {
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        analyze_with_engine(&self.0, self, input)
    }
}

impl EngineLanguage for Prepared {
    fn repair_syntax(&self, _: &str) -> Option<String> {
        None
    }
    fn builtin_identity(&self, name: &str, kind: DeclKind) -> ExternalIdentity {
        ExternalIdentity {
            package: Package {
                manager: "cargo".into(),
                name: "std".into(),
                version: String::new(),
            },
            descriptors: vec![Descriptor::Term(name.to_owned())],
            kind: symbol_kind(kind),
            display_name: name.to_owned(),
        }
    }
    fn outside_identity(&self, outside: &scippy_engine::Outside) -> ExternalIdentity {
        let mut descriptors: Vec<Descriptor> = outside
            .path()
            .iter()
            .map(|s| Descriptor::Namespace(s.clone()))
            .collect();
        let name = outside.name().unwrap_or("").to_owned();
        let kind = if outside.name().is_some() {
            descriptors.push(Descriptor::Term(name.clone()));
            SymbolKind::Variable
        } else {
            SymbolKind::Module
        };
        ExternalIdentity {
            package: Package {
                manager: "cargo".into(),
                name: outside
                    .path()
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "std".into()),
                version: String::new(),
            },
            descriptors,
            kind,
            display_name: name,
        }
    }
}
