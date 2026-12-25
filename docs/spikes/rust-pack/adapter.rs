//! The Rust pack wired into the core: the least that `scippy index` needs.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use scippy_core::{
    DeclKind, Descriptor, Engine, EngineLanguage, ExternalIdentity, Identity, LanguagePack,
    Manifest, NativeAnalysis, NativeInput, NativeOutput, Package, PrepareError, PreparedPack,
    ProjectModel, ProjectRelativePath, Reach, RootMode, Scope, SymbolKind, analyze_with_engine,
};
use scippy_engine::Pack;

pub struct RustPack;

fn pack() -> Result<&'static Arc<Pack>, &'static str> {
    static PACK: OnceLock<Result<Arc<Pack>, String>> = OnceLock::new();
    PACK.get_or_init(|| {
        Pack::load(&crate::pack_source(), &crate::grammars())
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
        let pack = pack().map_err(|m| PrepareError {
            pack: self.id(),
            message: format!("the embedded pack does not load: {m}"),
        })?;
        Ok(Box::new(Prepared(Arc::clone(pack))))
    }
}

impl NativeAnalysis for RustPack {
    fn default_package(&self) -> Package {
        Package { manager: "cargo".into(), name: ".".into(), version: String::new() }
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

/// `src/a/b.rs` is the module `a::b`; `mod.rs`, `lib.rs`, `main.rs` name their folder.
fn module_descriptors(path: &ProjectRelativePath) -> Vec<Descriptor> {
    let p = path.as_str();
    let p = p.strip_prefix("src/").unwrap_or(p);
    let p = p.strip_suffix(".rs").unwrap_or(p);
    p.split('/')
        .filter(|s| !matches!(*s, "mod" | "lib" | "main"))
        .map(|s| Descriptor::Namespace(s.to_owned()))
        .collect()
}

fn symbol_kind(kind: DeclKind) -> SymbolKind {
    match kind {
        DeclKind::Function => SymbolKind::Function,
        DeclKind::Class => SymbolKind::Class,
        DeclKind::Parameter => SymbolKind::Parameter,
        _ => SymbolKind::Variable,
    }
}

impl ProjectModel for Model {
    fn resolver_globals(&self, _: &ProjectRelativePath) -> Vec<(String, String)> {
        Vec::new()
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
            descriptors.push(Descriptor::Method { name: s.name.clone(), disambiguator: String::new() });
        }
        descriptors.push(match declaration.kind {
            DeclKind::Function => Descriptor::Method { name: declaration.name.clone(), disambiguator: String::new() },
            DeclKind::Class => Descriptor::Type(declaration.name.clone()),
            DeclKind::Parameter => Descriptor::Parameter(declaration.name.clone()),
            _ => Descriptor::Term(declaration.name.clone()),
        });
        Identity {
            reach: if local { Reach::Document } else { Reach::Global },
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
    /// The pack lists no builtins, so the engine never asks.
    fn builtin_identity(&self, name: &str, kind: DeclKind) -> ExternalIdentity {
        ExternalIdentity {
            package: Package { manager: "cargo".into(), name: "std".into(), version: String::new() },
            descriptors: vec![Descriptor::Term(name.to_owned())],
            kind: symbol_kind(kind),
            display_name: name.to_owned(),
        }
    }
}
