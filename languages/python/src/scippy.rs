//! The Python pack on the Scippy engine.
//!
//! The pack is native: the engine reads the files and resolves the references, and the core
//! writes the index. The table and the queries of the pack are in the folder `pack`. This crate
//! embeds them, so a binary needs no file beside it. The project model, the package, the
//! manifest problems, the shadowed files, and the repair of the syntax are the ones of
//! [`PythonPack`], so both engines give one declaration the same symbol.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use scippy_core::{
    Analysis, DeclKind, Descriptor, Engine, EngineLanguage, ExternalIdentity, InputProblem,
    LanguagePack, Manifest, NativeAnalysis, NativeInput, NativeOutput, Package, PrepareError,
    PreparedPack, ProjectModel, ProjectRelativePath, RootMode, Scope, analyze_with_engine,
};
use scippy_engine::{Grammar, Grammars, Pack, PackSource};

use super::{BUILTINS_MODULE, PythonModel, PythonPack, describe, stub_version};

/// The Python pack that uses the Scippy engine. `PythonPack` is the one that uses Stack Graphs.
pub struct PythonScippyPack;

/// The files of the pack, as the folder `pack` holds them.
fn pack_source() -> PackSource {
    PackSource {
        table: include_str!("../pack/pack.toml").to_owned(),
        queries: [
            ("declarations.scm", include_str!("../pack/declarations.scm")),
            ("scopes.scm", include_str!("../pack/scopes.scm")),
            ("types.scm", include_str!("../pack/types.scm")),
        ]
        .map(|(name, text)| (name.to_owned(), text.to_owned()))
        .into(),
    }
}

/// The pack, loaded once. The message holds the reason when the embedded files do not load.
fn pack() -> Result<&'static Arc<Pack>, &'static str> {
    static PACK: OnceLock<Result<Arc<Pack>, String>> = OnceLock::new();
    PACK.get_or_init(|| {
        let grammars = Grammars::new().with("python", Grammar::new(tree_sitter_python::LANGUAGE));
        Pack::load(&pack_source(), &grammars)
            .map(Arc::new)
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(String::as_str)
}

impl LanguagePack for PythonScippyPack {
    fn id(&self) -> &'static str {
        PythonPack.id()
    }

    fn scip_language(&self) -> &'static str {
        PythonPack.scip_language()
    }

    fn accepts(&self, path: &Path) -> bool {
        PythonPack.accepts(path)
    }

    fn engine(&self) -> Option<Engine<'_>> {
        Some(Engine::Native(self))
    }

    fn prepare(&self, _: &Path, _: RootMode) -> Result<Box<dyn PreparedPack>, PrepareError> {
        let pack = pack().map_err(|message| PrepareError {
            pack: self.id(),
            message: format!("the embedded pack does not load: {message}"),
        })?;
        let stub = tree_sitter_stack_graphs_python::STACK_GRAPHS_BUILTINS_SOURCE;
        Ok(Box::new(Prepared {
            pack: Arc::clone(pack),
            stdlib: PythonModel::stdlib(&stub_version(stub)),
            builtins: builtin_kinds(stub),
        }))
    }
}

impl NativeAnalysis for PythonScippyPack {
    fn default_package(&self) -> Package {
        PythonPack.default_package()
    }

    fn manifest_name(&self) -> Option<&'static str> {
        PythonPack.manifest_name()
    }

    fn project_model(
        &self,
        root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        PythonPack.project_model(root, files, manifests)
    }

    fn input_problems(
        &self,
        root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Vec<InputProblem> {
        PythonPack.input_problems(root, files, manifests)
    }
}

/// The pack of one run.
struct Prepared {
    pack: Arc<Pack>,
    /// The package of the builtins.
    stdlib: Package,
    /// The classes and the functions of the builtins stub. Any other name is a variable.
    builtins: BTreeMap<String, DeclKind>,
}

impl PreparedPack for Prepared {
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        analyze_with_engine(&self.pack, self, input)
    }
}

impl EngineLanguage for Prepared {
    fn repair_syntax(&self, source: &str) -> Option<String> {
        PythonPack.repair_syntax(source)
    }

    fn builtin_identity(&self, name: &str) -> ExternalIdentity {
        let kind = self
            .builtins
            .get(name)
            .copied()
            .unwrap_or(DeclKind::Variable);
        let module = vec![Descriptor::Namespace(BUILTINS_MODULE.to_owned())];
        let declaration = Scope {
            kind,
            name: name.to_owned(),
        };
        let identity = describe(module, &[], &declaration, &[]);
        ExternalIdentity {
            package: self.stdlib.clone(),
            descriptors: identity.descriptors,
            kind: identity.kind,
            display_name: identity.display_name,
        }
    }
}

/// The kind of each class and function that the builtins stub declares at its top level.
fn builtin_kinds(stub: &str) -> BTreeMap<String, DeclKind> {
    let name = |rest: &str| {
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
    };
    stub.lines()
        .filter_map(|line| {
            if let Some(rest) = line.strip_prefix("class ") {
                Some((name(rest), DeclKind::Class))
            } else {
                line.strip_prefix("def ")
                    .map(|rest| (name(rest), DeclKind::Function))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A broken embedded pack must fail here, not in the hands of a user.
    #[test]
    fn the_embedded_pack_loads() {
        if let Err(message) = pack() {
            panic!("the embedded pack does not load: {message}");
        }
        assert!(
            PythonScippyPack
                .prepare(Path::new("."), RootMode::All)
                .is_ok()
        );
    }

    /// The embedded files are the files of the folder, so a new query file cannot be missed.
    #[test]
    fn the_embedded_pack_is_the_folder() {
        let folder = PackSource::read_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("pack"))
            .expect("the pack folder reads");
        let embedded = pack_source();
        assert_eq!(embedded.table, folder.table);
        let mut queries = embedded.queries;
        queries.sort();
        assert_eq!(queries, folder.queries);
    }

    /// The core reads the manifest by the name that the pack gives, and the engine must claim it.
    #[test]
    fn the_engine_claims_the_manifest_that_the_core_reads() {
        let name = PythonScippyPack.manifest_name().expect("a manifest name");
        let path = ProjectRelativePath::new(name).unwrap();
        let claim = pack().unwrap().claims(&path);
        assert_eq!(claim, Some(scippy_engine::Claim::Manifest));
    }

    #[test]
    fn the_builtins_have_the_kind_of_the_stub() {
        let kinds = builtin_kinds(tree_sitter_stack_graphs_python::STACK_GRAPHS_BUILTINS_SOURCE);
        assert_eq!(kinds.get("str"), Some(&DeclKind::Class));
        assert_eq!(kinds.get("len"), Some(&DeclKind::Function));
        assert_eq!(kinds.get("__name__"), None);
    }
}
