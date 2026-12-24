//! The Python pack on the Scippy engine.
//!
//! The pack is native: the engine reads the files and resolves the references, and the core
//! writes the index. The table and the queries of the pack are in the folder `pack`. This crate
//! embeds them, so a binary needs no file beside it. The project model, the package, the
//! manifest problems, the shadowed files, and the repair of the syntax are the ones of
//! [`PythonPack`], so both engines give one declaration the same symbol.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use scippy_core::{
    Analysis, DeclKind, Descriptor, Engine, EngineLanguage, ExternalIdentity, HeaderSupertype,
    HierarchyFailure, InputProblem, LanguagePack, Manifest, NativeAnalysis, NativeInput,
    NativeOutput, Package, PrepareError, PreparedPack, ProjectFile, ProjectModel,
    ProjectRelativePath, Redeclaration, RootMode, Scope, SymbolKind, analyze_with_engine,
};
use scippy_engine::{Claim, Grammar, Grammars, Listing, Outside, Pack, PackSource};

use super::{BUILTINS_MODULE, PythonModel, PythonPack, STDLIB_MANAGER, describe, stub_version};

/// The Python pack that uses the Scippy engine. `PythonPack` is the one that uses Stack Graphs.
pub struct PythonScippyPack;

/// The files of the pack, as the folder `pack` holds them.
fn pack_source() -> PackSource {
    PackSource {
        table: include_str!("../pack/pack.toml").to_owned(),
        queries: [
            ("declarations.scm", include_str!("../pack/declarations.scm")),
            ("match.scm", include_str!("../pack/match.scm")),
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
        _root: &Path,
        files: &[ProjectRelativePath],
        manifests: &[Manifest],
    ) -> Box<dyn ProjectModel> {
        Box::new(PythonModel::new(files, manifests).with_given_targets())
    }

    fn hierarchy_failure(&self) -> HierarchyFailure {
        PythonPack.hierarchy_failure()
    }

    fn redeclaration(&self) -> Redeclaration {
        PythonPack.redeclaration()
    }

    fn omitted_supertypes(&self, header: &[HeaderSupertype<'_>]) -> Vec<usize> {
        PythonPack.omitted_supertypes(header)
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
}

impl PreparedPack for Prepared {
    fn analyze(&self, input: &NativeInput) -> NativeOutput {
        analyze_with_engine(&self.pack, self, input)
    }

    /// Every `pyproject.toml` that the engine claims: its search roots come from all of them.
    fn manifest_files(&self, files: &[ProjectFile]) -> Vec<ProjectRelativePath> {
        files
            .iter()
            .filter(|f| self.pack.claims(&f.path) == Some(Claim::Manifest))
            .map(|f| f.path.clone())
            .collect()
    }
}

impl EngineLanguage for Prepared {
    fn repair_syntax(&self, source: &str) -> Option<String> {
        PythonPack.repair_syntax(source)
    }

    fn builtin_identity(&self, name: &str, kind: DeclKind) -> ExternalIdentity {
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

    /// A module is a namespace of its path, and a name in it is a term below the namespaces. The
    /// engine does not know what the name is, and the stubs write an alias such as `List = list`
    /// as a name of its own, so the symbol of a name is not the symbol of what it aliases.
    fn outside_identity(&self, outside: &Outside) -> ExternalIdentity {
        let mut descriptors: Vec<Descriptor> = outside
            .path()
            .iter()
            .map(|segment| Descriptor::Namespace(segment.clone()))
            .collect();
        let (kind, display_name) = match outside.name() {
            Some(name) => {
                descriptors.push(Descriptor::Term(name.to_owned()));
                (SymbolKind::Unspecified, name.to_owned())
            }
            None => (
                SymbolKind::Module,
                outside.path().last().cloned().unwrap_or_default(),
            ),
        };
        ExternalIdentity {
            package: self.outside_package(outside),
            descriptors,
            kind,
            display_name,
        }
    }
}

impl Prepared {
    /// The package of an outside module. The standard library has its own package, at the version
    /// of the builtins. Any other module is in the package that its first name gives, and the
    /// engine does not know its version.
    fn outside_package(&self, outside: &Outside) -> Package {
        match (outside.listing(), outside.path().first()) {
            (Listing::Unlisted, Some(first)) => Package {
                manager: STDLIB_MANAGER.to_owned(),
                name: first.clone(),
                version: String::new(),
            },
            _ => self.stdlib.clone(),
        }
    }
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
}
